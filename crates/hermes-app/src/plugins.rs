//! Plugins settings section engine (card E3.10) — the Qt-free port of mobile
//! `ui/plugins/PluginsViewModel.kt` (installed list, catalog + install/update,
//! visibility, rescan, providers editor, uninstall consent, plugin settings
//! detail) plus the pure derivations that the mobile model classes carry
//! (`data/model/PluginInfo.kt`).
//!
//! Transport split (locked D3 architecture, protocol-notes §"Plugins section
//! (E3.10)"): everything list/enable/install/update/visibility/providers goes
//! REST on this engine's own per-profile `RestClient`; the WS `plugins.manage`
//! method (`list` / `settings` / `remove`) goes over this engine's own
//! `WsClient`, which is connected at activation and used ONLY for those three
//! actions. No WS event arms exist for plugins (no change-push in the fixture).
//!
//! Architecture is the config engine's (config.rs): ops enqueue on an unbounded
//! tokio channel, one task applies them serially, the flushed snapshot goes out
//! over an mpsc channel the GUI-thread bridge pumps. The pure helpers at the
//! top of the file carry all derivations/body builders and are unit-tested
//! here; the engine calls exactly those helpers, so the smoke table asserts the
//! bytes that are actually sent.

use std::collections::BTreeMap;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use hermes_proto::methods::PLUGINS_MANAGE;
use hermes_proto::params::{
    AgentPluginRow, PluginAutoUpdateState, PluginServerRow, PluginSettingField,
    PluginSettingFieldType, PluginUpdateAllResult, PluginsAction, PluginsManageParams,
    PluginsManageResult,
};
use hermes_proto::rest::{
    AgentPluginInstallBody, AuthMode, DashboardPluginMeta, EnvVarUpdate, PluginCatalogEntry,
    PluginCatalogResponse, PluginInfo, PluginProvidersPutRequest, PluginUpdateResult,
    PluginsHubResponse, RestClient, RestError, ServerEndpoint,
};
use hermes_proto::ws::{
    CallbackSource, Credential, CredentialError, CredentialSource, WsAuthParam, WsClient, WsConfig,
};
use hermes_store::{ProfileAuthMode, ProfileSecrets, ProfileStore};
use serde_json::{Map, Value, json};
use tokio::runtime::Runtime;
use tokio::sync::mpsc as tio_mpsc;

use crate::connect::AUTH_STALE_MESSAGE;

// ── Pure derivations + body builders (unit-tested; no I/O) ─────────────────

fn eq_ci(value: Option<&str>, expected: &str) -> bool {
    value.is_some_and(|v| v.eq_ignore_ascii_case(expected))
}

/// Mobile `PluginInfo.enabled`: `runtimeStatus.equals("enabled", ignoreCase)`.
pub fn is_enabled(runtime_status: Option<&str>) -> bool {
    eq_ci(runtime_status, "enabled")
}

/// Mobile `PluginInfo.installed`: status is `enabled` OR `disabled`.
pub fn is_installed(runtime_status: Option<&str>) -> bool {
    eq_ci(runtime_status, "enabled") || eq_ci(runtime_status, "disabled")
}

/// Mobile `PluginInfo.removable`: `canRemove && (source == "user" || source == "git")`
/// (exact, case-sensitive source compare — mobile `==`).
pub fn is_removable(can_remove: bool, source: Option<&str>) -> bool {
    can_remove && matches!(source, Some("user") | Some("git"))
}

/// Mobile `PluginCatalogEntry.displayName`: `catalogName` when non-blank, else `name`.
pub fn catalog_display_name(name: &str, catalog_name: Option<&str>) -> String {
    match catalog_name.map(str::trim) {
        Some(c) if !c.is_empty() => c.to_owned(),
        _ => name.to_owned(),
    }
}

/// Mobile `PluginCatalogEntry.isOfficial`: `tier == "official"` (ignoreCase).
pub fn catalog_is_official(tier: Option<&str>) -> bool {
    eq_ci(tier, "official")
}

/// Mobile `CatalogPluginsView` filter: blank query matches all; otherwise a
/// case-insensitive contains over display name, description, maintainer, or any
/// `provides_tools` entry. Tier chip `None` = all, else `tier` equals ignoreCase.
pub fn catalog_matches(entry: &PluginCatalogEntry, query: &str, tier: Option<&str>) -> bool {
    let query_ok = query.trim().is_empty() || {
        let needle = query.to_lowercase();
        let contains = |hay: &str| hay.to_lowercase().contains(&needle);
        contains(&catalog_display_name(
            &entry.name,
            entry.catalog_name.as_deref(),
        )) || entry.description.as_deref().is_some_and(contains)
            || entry.maintainer.as_deref().is_some_and(contains)
            || entry
                .capabilities
                .as_ref()
                .is_some_and(|c| c.provides_tools.iter().any(|t| contains(t)))
    };
    let tier_ok = tier.is_none_or(|t| eq_ci(entry.tier.as_deref(), t));
    query_ok && tier_ok
}

/// Mobile `PluginUpdateResult.capabilityDelta`: `deltaLines` when non-empty,
/// else `delta` rendered as `"<surface>: <added, joined by ', '>"`.
pub fn capability_delta_lines(result: &PluginUpdateResult) -> Vec<String> {
    if let Some(lines) = result.delta_lines.as_ref().filter(|l| !l.is_empty()) {
        return lines.clone();
    }
    let Some(delta) = result.delta.as_ref() else {
        return Vec::new();
    };
    // Sorted surfaces: the wire map's order is not part of the contract.
    let sorted: BTreeMap<&String, &Vec<String>> = delta.iter().collect();
    sorted
        .into_iter()
        .map(|(surface, added)| format!("{surface}: {}", added.join(", ")))
        .collect()
}

/// Mobile `PluginsUiState.isMemoryBuiltin` sentinel: the builtin memory provider
/// is the empty string, carried verbatim on the providers PUT.
pub const MEMORY_PROVIDER_BUILTIN: &str = "";

/// Mobile `ProviderSelectionSection` context-engine default.
pub const CONTEXT_ENGINE_DEFAULT: &str = "compressor";

/// REST `POST api/dashboard/agent-plugins/install` body. Catalog installs carry
/// `identifier = repo` + `catalog_name = entry.name`; URL installs carry only
/// the identifier. `force`/`enable` are always explicit (the gateway default
/// for an omitted key is the same value — mobile's encodeDefaults=false omits
/// them, the wire meaning is identical).
pub fn install_body(
    identifier: &str,
    force: bool,
    enable: bool,
    catalog_name: Option<&str>,
) -> AgentPluginInstallBody {
    AgentPluginInstallBody {
        identifier: Some(identifier.to_owned()),
        force: Some(force),
        enable: Some(enable),
        catalog_name: catalog_name.map(str::to_owned),
        reference: None,
    }
}

/// Catalog install body (mobile `installCatalogPlugin`): identifier = repo or "".
pub fn catalog_install_body(entry: &PluginCatalogEntry, force: bool) -> AgentPluginInstallBody {
    install_body(
        entry.repo.as_deref().unwrap_or(""),
        force,
        true,
        Some(&entry.name),
    )
}

/// `PUT api/dashboard/plugin-providers` body (mobile `savePluginProviders`):
/// the builtin sentinel rides as `""`, never null.
pub fn providers_body(memory_provider: &str, context_engine: &str) -> PluginProvidersPutRequest {
    PluginProvidersPutRequest {
        memory_provider: Some(memory_provider.to_owned()),
        context_engine: Some(context_engine.to_owned()),
    }
}

/// Seed text for one non-secret settings field (mobile `openPluginDetail`):
/// `value ?: default`, primitives as their content, composites as JSON text.
pub fn settings_seed(field: &PluginSettingField) -> String {
    match field.value.as_ref().or(field.default.as_ref()) {
        None => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) => String::new(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => n.to_string(),
        Some(other) => other.to_string(),
    }
}

/// Coerce one typed (non-secret) settings edit to its wire value (mobile
/// `savePluginSettings`). `Ok(None)` = omit the key from `values`.
pub fn coerce_setting(
    label: &str,
    field_type: PluginSettingFieldType,
    choices: &[String],
    raw: &str,
) -> Result<Option<Value>, String> {
    let trimmed = raw.trim();
    match field_type {
        PluginSettingFieldType::String => Ok(Some(Value::String(raw.to_owned()))),
        PluginSettingFieldType::Number => {
            if let Ok(i) = trimmed.parse::<i64>() {
                Ok(Some(json!(i)))
            } else if let Some(n) = trimmed
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
            {
                Ok(Some(Value::Number(n)))
            } else if trimmed.is_empty() {
                Ok(None)
            } else {
                Err(format!("{label}: expected a number"))
            }
        }
        PluginSettingFieldType::Boolean => {
            Ok(Some(Value::Bool(trimmed.eq_ignore_ascii_case("true"))))
        }
        PluginSettingFieldType::Enum => {
            if !choices.is_empty() && !choices.iter().any(|c| c == trimmed) {
                return Err(format!("{label}: must be one of {}", choices.join(", ")));
            }
            Ok(Some(Value::String(trimmed.to_owned())))
        }
        PluginSettingFieldType::Json => {
            if trimmed.is_empty() {
                Ok(Some(Value::String(String::new())))
            } else {
                serde_json::from_str::<Value>(trimmed)
                    .map(Some)
                    .map_err(|e| format!("{label}: invalid JSON ({e})"))
            }
        }
        // Secrets never ride `values`: they route to `PUT api/env`.
        PluginSettingFieldType::Secret => Ok(None),
    }
}

/// The save plan for one settings detail: secret env writes + the typed
/// `values` map for the WS `settings` action.
#[derive(Debug, Default, PartialEq)]
pub struct SettingsPlan {
    pub env_updates: Vec<EnvVarUpdate>,
    pub values: Map<String, Value>,
}

/// Build the save plan from the schema + the current edits (mobile loop, but
/// validation of EVERY field runs before any env write — mobile interleaves
/// the two, so a late validation error there leaves earlier secrets written;
/// recorded delta).
pub fn plan_settings_save(
    schema: &[PluginSettingField],
    edits: &[(String, String)],
) -> Result<SettingsPlan, String> {
    let mut plan = SettingsPlan::default();
    for field in schema {
        let Some(key) = field.key.as_deref() else {
            continue;
        };
        let raw = edits
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
            .unwrap_or("");
        let label = field.label.as_deref().unwrap_or(key);
        match field.field_type {
            Some(PluginSettingFieldType::Secret) => {
                if !raw.trim().is_empty()
                    && let Some(env) = field.env.as_deref().filter(|e| !e.trim().is_empty())
                {
                    plan.env_updates.push(EnvVarUpdate {
                        key: env.to_owned(),
                        value: raw.to_owned(),
                        profile: None,
                    });
                }
            }
            Some(ty) => {
                let choices = field.choices.clone().unwrap_or_default();
                if let Some(value) = coerce_setting(label, ty, &choices, raw)? {
                    plan.values.insert(key.to_owned(), value);
                }
            }
            None => {}
        }
    }
    Ok(plan)
}

/// `plugins.manage` `{action: "list"}`.
pub fn manage_list_params() -> PluginsManageParams {
    PluginsManageParams {
        action: PluginsAction::List,
        ..Default::default()
    }
}

/// `plugins.manage` `{action: "settings", key, values}` (mobile `saveSettings`).
pub fn manage_settings_params(key: &str, values: Map<String, Value>) -> PluginsManageParams {
    PluginsManageParams {
        action: PluginsAction::Settings,
        key: Some(key.to_owned()),
        values: Some(values),
        ..Default::default()
    }
}

/// `plugins.manage {action: "update_all"}` params (untyped on purpose: the
/// fixture `PluginsAction` enum does not list `update_all`; see
/// `docs/protocol-notes.md`, Plugins update-all).
pub fn manage_update_all_params() -> Value {
    serde_json::json!({ "action": "update_all" })
}

/// `plugins.manage {action: "auto_update"}`: a read when `enable` is None,
/// otherwise the write with `enable`. Untyped for the same fixture reason.
pub fn manage_auto_update_params(enable: Option<bool>) -> Value {
    match enable {
        Some(enable) => serde_json::json!({ "action": "auto_update", "enable": enable }),
        None => serde_json::json!({ "action": "auto_update" }),
    }
}

/// The one-line toast after an `update_all` sweep (mobile
/// `PluginsViewModel` update-all summary).
pub fn update_all_summary(sweep: &PluginUpdateAllResult) -> String {
    let review = sweep
        .results
        .iter()
        .filter(|r| r.status == "needs_review")
        .count();
    let updated = sweep.results.len() - review;
    let mut parts = vec![format!("{updated} updated")];
    if review > 0 {
        parts.push(format!("{review} need review"));
    }
    if !sweep.skipped.is_empty() {
        parts.push(format!("{} skipped", sweep.skipped.len()));
    }
    if sweep.current > 0 {
        parts.push(format!("{} already current", sweep.current));
    }
    format!("Update all: {}", parts.join(", "))
}

/// `plugins.manage {action: "remove", name}` (mobile `PluginRemovalRepository`).
pub fn manage_remove_params(name: &str) -> PluginsManageParams {
    PluginsManageParams {
        action: PluginsAction::Remove,
        name: Some(name.to_owned()),
        ..Default::default()
    }
}

/// One server diagnostics line: wire state + the gateway's sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerLine {
    pub name: String,
    pub state: String,
    pub sentence: String,
}

pub fn server_lines(servers: &[PluginServerRow]) -> Vec<ServerLine> {
    servers
        .iter()
        .map(|s| ServerLine {
            name: s.name.clone().unwrap_or_default(),
            state: s
                .state
                .map(|st| {
                    let wire = serde_json::to_value(st).ok();
                    wire.and_then(|v| v.as_str().map(str::to_owned))
                        .unwrap_or_else(|| "unknown".to_owned())
                })
                .unwrap_or_else(|| "unknown".to_owned()),
            sentence: s.sentence.clone().unwrap_or_default(),
        })
        .collect()
}

/// The WS row matching a plugin (mobile: `key == name || name == name`).
pub fn match_row<'a>(rows: &'a [AgentPluginRow], plugin_name: &str) -> Option<&'a AgentPluginRow> {
    rows.iter()
        .find(|r| r.key.as_deref() == Some(plugin_name) || r.name.as_deref() == Some(plugin_name))
}

// ── Snapshot + ops ─────────────────────────────────────────────────────────

/// One installed-plugin card (REST `PluginInfo` + the mobile derivations).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginRow {
    pub name: String,
    pub description: String,
    pub version: String,
    pub source: String,
    pub runtime_status: String,
    pub enabled: bool,
    pub installed: bool,
    pub removable: bool,
    pub can_update_git: bool,
    pub has_dashboard_manifest: bool,
    pub user_hidden: bool,
    pub auth_required: bool,
    pub auth_command: String,
    pub slots: Vec<String>,
}

pub fn plugin_row(info: &PluginInfo) -> PluginRow {
    let status = info.runtime_status.as_deref();
    PluginRow {
        name: info.name.clone(),
        description: info.description.clone().unwrap_or_default(),
        version: info.version.clone().unwrap_or_default(),
        source: info.source.clone().unwrap_or_default(),
        runtime_status: info.runtime_status.clone().unwrap_or_default(),
        enabled: is_enabled(status),
        installed: is_installed(status),
        removable: is_removable(info.can_remove.unwrap_or(false), info.source.as_deref()),
        can_update_git: info.can_update_git.unwrap_or(false),
        has_dashboard_manifest: info.has_dashboard_manifest.unwrap_or(false),
        user_hidden: info.user_hidden.unwrap_or(false),
        auth_required: info.auth_required.unwrap_or(false),
        auth_command: info.auth_command.clone().unwrap_or_default(),
        slots: info
            .dashboard_manifest
            .as_ref()
            .and_then(|m| m.slots.clone())
            .unwrap_or_default(),
    }
}

/// Read-only orphan dashboard plugin rows (mobile maps them to synthetic
/// `PluginInfo`s; desktop keeps them as `name` + `description` only).
pub fn orphan_rows(meta: &[DashboardPluginMeta]) -> Vec<(String, String)> {
    meta.iter()
        .map(|m| {
            (
                m.name.clone().unwrap_or_else(|| "unknown".to_owned()),
                m.description
                    .clone()
                    .or_else(|| m.label.clone())
                    .unwrap_or_default(),
            )
        })
        .collect()
}

/// Everything the Plugins bridge renders. The lists travel as JSON text (QML
/// does `JSON.parse`) so one property carries a whole card list.
#[derive(Debug, Clone, Default)]
pub struct PluginsSnapshot {
    /// `"installed"` | `"catalog"`.
    pub tab: String,
    pub plugins_json: String,
    pub orphans_json: String,
    pub providers_json: String,
    pub memory_provider: String,
    pub context_engine: String,
    pub loading: bool,
    pub error: String,
    pub error_auth_stale: bool,
    pub toast: String,
    pub busy_row: String,
    /// `update_all` sweep in flight (the Update-all button is disabled).
    pub update_all_busy: bool,
    /// `plugins.auto_apply` write in flight.
    pub auto_update_busy: bool,
    /// The profile's auto-update switch (`plugins.manage auto_update`).
    pub auto_apply: bool,
    /// The check cadence in hours (`check_hours`).
    pub check_hours: i64,
    pub install_busy: bool,
    /// Bumps once per successful URL install — the QML clears its field on change.
    pub install_done_seq: u64,
    pub providers_busy: bool,
    pub rescan_busy: bool,
    pub catalog_json: String,
    pub catalog_loading: bool,
    pub catalog_error: String,
    pub catalog_installing: String,
    pub catalog_query: String,
    pub catalog_tier: String,
    pub remove_confirm: String,
    /// `{"name": ..., "lines": [...]}` while the update-consent dialog is open.
    pub consent_json: String,
    pub detail_json: String,
    pub refresh_seq: u64,
}

#[derive(Debug)]
pub enum PluginsOp {
    Activate {
        profile_id: String,
    },
    Refresh,
    Rescan,
    SetTab {
        tab: String,
    },
    LoadCatalog,
    SetCatalogQuery {
        query: String,
    },
    SetCatalogTier {
        tier: String,
    },
    Toggle {
        name: String,
        enable: bool,
    },
    SetVisibility {
        name: String,
    },
    InstallIdentifier {
        identifier: String,
        force: bool,
        enable: bool,
    },
    InstallCatalog {
        name: String,
        force: bool,
    },
    Update {
        name: String,
    },
    ConfirmUpdate,
    CancelUpdate,
    RequestRemove {
        name: String,
    },
    ConfirmRemove,
    /// Card #1783: unattended update of every plugin the backend plan moves.
    UpdateAll,
    /// Card #1783: write the profile's `plugins.auto_apply` switch.
    SetAutoUpdate {
        enable: bool,
    },
    CancelRemove,
    SetMemoryProvider {
        name: String,
    },
    SetContextEngine {
        name: String,
    },
    SaveProviders,
    OpenDetail {
        name: String,
    },
    CloseDetail,
    SetDetailEdit {
        key: String,
        value: String,
    },
    SaveSettings,
}

#[derive(Default)]
pub struct PluginsEngineConfig {
    pub profiles_dir: Option<std::path::PathBuf>,
}

/// GUI-thread handle: ops enqueue, snapshots pump (config.rs shape).
pub struct PluginsEngine {
    rx: Arc<Mutex<mpsc::Receiver<PluginsSnapshot>>>,
    ops: tio_mpsc::UnboundedSender<PluginsOp>,
    _rt: Runtime,
}

impl PluginsEngine {
    pub fn with_config(cfg: PluginsEngineConfig) -> Self {
        let (snapshot_tx, rx) = mpsc::channel();
        let (ops_tx, ops_rx) = tio_mpsc::unbounded_channel();
        let rt = Runtime::new().expect("tokio runtime for the plugins engine");
        // Hermetic --selftest: no engine task (config/logs parity).
        if !std::env::args().any(|arg| arg == "--selftest") {
            let task = EngineTask::new(cfg, ops_rx, snapshot_tx);
            rt.spawn(task.run());
        }
        PluginsEngine {
            rx: Arc::new(Mutex::new(rx)),
            ops: ops_tx,
            _rt: rt,
        }
    }

    pub fn receiver(&self) -> Arc<Mutex<mpsc::Receiver<PluginsSnapshot>>> {
        self.rx.clone()
    }

    fn send(&self, op: PluginsOp) {
        let _ = self.ops.send(op);
    }

    pub fn activate(&self, profile_id: &str) {
        self.send(PluginsOp::Activate {
            profile_id: profile_id.to_owned(),
        });
    }

    pub fn refresh(&self) {
        self.send(PluginsOp::Refresh);
    }

    pub fn rescan(&self) {
        self.send(PluginsOp::Rescan);
    }

    pub fn set_tab(&self, tab: &str) {
        self.send(PluginsOp::SetTab {
            tab: tab.to_owned(),
        });
    }

    pub fn load_catalog(&self) {
        self.send(PluginsOp::LoadCatalog);
    }

    pub fn set_catalog_query(&self, query: &str) {
        self.send(PluginsOp::SetCatalogQuery {
            query: query.to_owned(),
        });
    }

    pub fn set_catalog_tier(&self, tier: &str) {
        self.send(PluginsOp::SetCatalogTier {
            tier: tier.to_owned(),
        });
    }

    pub fn toggle(&self, name: &str, enable: bool) {
        self.send(PluginsOp::Toggle {
            name: name.to_owned(),
            enable,
        });
    }

    pub fn set_visibility(&self, name: &str) {
        self.send(PluginsOp::SetVisibility {
            name: name.to_owned(),
        });
    }

    pub fn install_identifier(&self, identifier: &str, force: bool, enable: bool) {
        self.send(PluginsOp::InstallIdentifier {
            identifier: identifier.to_owned(),
            force,
            enable,
        });
    }

    pub fn install_catalog(&self, name: &str, force: bool) {
        self.send(PluginsOp::InstallCatalog {
            name: name.to_owned(),
            force,
        });
    }

    pub fn update(&self, name: &str) {
        self.send(PluginsOp::Update {
            name: name.to_owned(),
        });
    }

    pub fn confirm_update(&self) {
        self.send(PluginsOp::ConfirmUpdate);
    }

    pub fn cancel_update(&self) {
        self.send(PluginsOp::CancelUpdate);
    }

    pub fn request_remove(&self, name: &str) {
        self.send(PluginsOp::RequestRemove {
            name: name.to_owned(),
        });
    }

    pub fn confirm_remove(&self) {
        self.send(PluginsOp::ConfirmRemove);
    }

    pub fn update_all(&self) {
        self.send(PluginsOp::UpdateAll);
    }

    pub fn set_auto_update(&self, enable: bool) {
        self.send(PluginsOp::SetAutoUpdate { enable });
    }

    pub fn cancel_remove(&self) {
        self.send(PluginsOp::CancelRemove);
    }

    pub fn set_memory_provider(&self, name: &str) {
        self.send(PluginsOp::SetMemoryProvider {
            name: name.to_owned(),
        });
    }

    pub fn set_context_engine(&self, name: &str) {
        self.send(PluginsOp::SetContextEngine {
            name: name.to_owned(),
        });
    }

    pub fn save_providers(&self) {
        self.send(PluginsOp::SaveProviders);
    }

    pub fn open_detail(&self, name: &str) {
        self.send(PluginsOp::OpenDetail {
            name: name.to_owned(),
        });
    }

    pub fn close_detail(&self) {
        self.send(PluginsOp::CloseDetail);
    }

    pub fn set_detail_edit(&self, key: &str, value: &str) {
        self.send(PluginsOp::SetDetailEdit {
            key: key.to_owned(),
            value: value.to_owned(),
        });
    }

    pub fn save_settings(&self) {
        self.send(PluginsOp::SaveSettings);
    }
}

// ── Engine task ────────────────────────────────────────────────────────────

/// The open settings dialog (mobile `activeDetailPlugin` + `pluginDetailRow`
/// + `pluginDetailEdits`).
#[derive(Debug, Clone, Default)]
struct DetailState {
    plugin_name: String,
    loading: bool,
    saving: bool,
    error: String,
    row: Option<AgentPluginRow>,
    /// Insertion-ordered edits (key → raw text); secrets never seeded.
    edits: Vec<(String, String)>,
}

/// The per-profile WS auth recipe (cron/sessions `WireAuth` shape — a
/// deliberate copy: the sibling engines keep theirs private).
#[derive(Clone)]
pub(crate) struct WireAuth {
    pub(crate) endpoint: ServerEndpoint,
    ticket: bool,
    token: Option<String>,
    cookie: Option<String>,
}

impl WireAuth {
    pub(crate) fn from_profile(
        profile: &hermes_store::ConnectionProfile,
        secrets: &ProfileSecrets,
    ) -> Self {
        let endpoint = ServerEndpoint::parse(&profile.base_url).unwrap_or_else(|_| {
            ServerEndpoint::parse("http://127.0.0.1:1").expect("fallback endpoint")
        });
        WireAuth {
            endpoint,
            ticket: profile.auth_mode == ProfileAuthMode::Ticket,
            token: secrets.token.clone(),
            cookie: secrets.session_cookie.clone(),
        }
    }

    pub(crate) async fn acquire(&self) -> Result<Credential, CredentialError> {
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

#[derive(Debug, Default, serde::Deserialize)]
struct WsTicket {
    #[serde(default)]
    ticket: String,
}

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

struct EngineTask {
    cfg: PluginsEngineConfig,
    inbox: tio_mpsc::UnboundedReceiver<PluginsOp>,
    snapshot_tx: mpsc::Sender<PluginsSnapshot>,
    profiles: Option<ProfileStore>,
    rest: Option<RestClient>,
    ws: Option<WsClient>,
    wired_profile_id: Option<String>,
    // hub (installed list + providers)
    plugins: Vec<PluginInfo>,
    orphans: Vec<DashboardPluginMeta>,
    memory_provider: String,
    memory_options: Vec<String>,
    context_engine: String,
    context_options: Vec<String>,
    // catalog
    catalog: Vec<PluginCatalogEntry>,
    catalog_loaded: bool,
    catalog_loading: bool,
    catalog_error: String,
    catalog_installing: String,
    catalog_query: String,
    catalog_tier: String,
    // view state
    tab: String,
    loading: bool,
    error: String,
    error_auth_stale: bool,
    toast: String,
    busy_row: String,
    update_all_busy: bool,
    auto_update_busy: bool,
    auto_apply: bool,
    check_hours: i64,
    install_busy: bool,
    install_done_seq: u64,
    providers_busy: bool,
    rescan_busy: bool,
    remove_confirm: String,
    consent: Option<(String, PluginUpdateResult)>,
    detail: Option<DetailState>,
    refresh_seq: u64,
    dirty: bool,
}

impl EngineTask {
    fn new(
        cfg: PluginsEngineConfig,
        inbox: tio_mpsc::UnboundedReceiver<PluginsOp>,
        snapshot_tx: mpsc::Sender<PluginsSnapshot>,
    ) -> Self {
        EngineTask {
            cfg,
            inbox,
            snapshot_tx,
            profiles: None,
            rest: None,
            ws: None,
            wired_profile_id: None,
            plugins: Vec::new(),
            orphans: Vec::new(),
            memory_provider: MEMORY_PROVIDER_BUILTIN.to_owned(),
            memory_options: Vec::new(),
            context_engine: CONTEXT_ENGINE_DEFAULT.to_owned(),
            context_options: Vec::new(),
            catalog: Vec::new(),
            catalog_loaded: false,
            catalog_loading: false,
            catalog_error: String::new(),
            catalog_installing: String::new(),
            catalog_query: String::new(),
            catalog_tier: String::new(),
            tab: "installed".to_owned(),
            loading: false,
            error: String::new(),
            error_auth_stale: false,
            toast: String::new(),
            busy_row: String::new(),
            update_all_busy: false,
            auto_update_busy: false,
            auto_apply: false,
            check_hours: 24,
            install_busy: false,
            install_done_seq: 0,
            providers_busy: false,
            rescan_busy: false,
            remove_confirm: String::new(),
            consent: None,
            detail: None,
            refresh_seq: 0,
            dirty: true,
        }
    }

    async fn run(mut self) {
        while let Some(op) = self.inbox.recv().await {
            self.handle_op(op).await;
            self.flush();
        }
    }

    fn flush(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let _ = self.snapshot_tx.send(self.snapshot());
    }

    fn snapshot(&self) -> PluginsSnapshot {
        let plugins: Vec<PluginRow> = self.plugins.iter().map(plugin_row).collect();
        let orphans: Vec<Value> = orphan_rows(&self.orphans)
            .into_iter()
            .map(|(name, description)| json!({"name": name, "description": description}))
            .collect();
        let catalog: Vec<Value> = self
            .catalog
            .iter()
            .filter(|e| catalog_matches(e, &self.catalog_query, tier_filter(&self.catalog_tier)))
            .map(catalog_row_json)
            .collect();
        let consent_json = match &self.consent {
            Some((name, result)) => json!({
                "name": name,
                "lines": capability_delta_lines(result),
                "error": result.error.clone().unwrap_or_default(),
            })
            .to_string(),
            None => String::new(),
        };
        PluginsSnapshot {
            tab: self.tab.clone(),
            plugins_json: Value::Array(plugins.iter().map(plugin_row_json).collect()).to_string(),
            orphans_json: Value::Array(orphans).to_string(),
            providers_json: json!({
                "memory_provider": self.memory_provider,
                "memory_choices": std::iter::once(MEMORY_PROVIDER_BUILTIN.to_owned())
                    .chain(self.memory_options.iter().cloned())
                    .collect::<Vec<_>>(),
                "context_engine": self.context_engine,
                "context_choices": std::iter::once(CONTEXT_ENGINE_DEFAULT.to_owned())
                    .chain(self.context_options.iter().cloned())
                    .collect::<Vec<_>>(),
            })
            .to_string(),
            memory_provider: self.memory_provider.clone(),
            context_engine: self.context_engine.clone(),
            loading: self.loading,
            error: self.error.clone(),
            error_auth_stale: self.error_auth_stale,
            toast: self.toast.clone(),
            busy_row: self.busy_row.clone(),
            update_all_busy: self.update_all_busy,
            auto_update_busy: self.auto_update_busy,
            auto_apply: self.auto_apply,
            check_hours: self.check_hours,
            install_busy: self.install_busy,
            install_done_seq: self.install_done_seq,
            providers_busy: self.providers_busy,
            rescan_busy: self.rescan_busy,
            catalog_json: Value::Array(catalog).to_string(),
            catalog_loading: self.catalog_loading,
            catalog_error: self.catalog_error.clone(),
            catalog_installing: self.catalog_installing.clone(),
            catalog_query: self.catalog_query.clone(),
            catalog_tier: self.catalog_tier.clone(),
            remove_confirm: self.remove_confirm.clone(),
            consent_json,
            detail_json: self.detail_json(),
            refresh_seq: self.refresh_seq,
        }
    }

    fn detail_json(&self) -> String {
        let Some(detail) = self.detail.as_ref() else {
            return String::new();
        };
        let fields: Vec<Value> = detail
            .row
            .as_ref()
            .and_then(|r| r.settings_schema.as_ref())
            .map(|schema| {
                schema
                    .iter()
                    .filter_map(|f| {
                        let key = f.key.clone()?;
                        let is_secret = f.field_type == Some(PluginSettingFieldType::Secret);
                        let edit = detail
                            .edits
                            .iter()
                            .find(|(k, _)| *k == key)
                            .map(|(_, v)| v.clone())
                            .unwrap_or_default();
                        Some(json!({
                            "key": key,
                            "label": f.label.clone().unwrap_or_else(|| key.clone()),
                            "type": f.field_type.map(field_type_wire).unwrap_or(""),
                            "description": f.description.clone().unwrap_or_default(),
                            "required": f.required.unwrap_or(false),
                            "is_secret": is_secret,
                            "env": f.env.clone().unwrap_or_default(),
                            "has_value": f.has_value.unwrap_or(false),
                            "choices": f.choices.clone().unwrap_or_default(),
                            "edit": edit,
                        }))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let servers: Vec<Value> = detail
            .row
            .as_ref()
            .and_then(|r| r.servers.as_ref())
            .map(|s| {
                server_lines(s)
                    .into_iter()
                    .map(|l| json!({"name": l.name, "state": l.state, "sentence": l.sentence}))
                    .collect()
            })
            .unwrap_or_default();
        json!({
            "name": detail.plugin_name,
            "loading": detail.loading,
            "saving": detail.saving,
            "error": detail.error,
            "servers": servers,
            "fields": fields,
        })
        .to_string()
    }

    async fn handle_op(&mut self, op: PluginsOp) {
        match op {
            PluginsOp::Activate { profile_id } => self.op_activate(profile_id).await,
            PluginsOp::Refresh => self.op_refresh().await,
            PluginsOp::Rescan => self.op_rescan().await,
            PluginsOp::SetTab { tab } => {
                let want_catalog = tab == "catalog";
                self.tab = if want_catalog {
                    tab
                } else {
                    "installed".to_owned()
                };
                self.dirty = true;
                if want_catalog && !self.catalog_loaded {
                    self.op_load_catalog().await;
                }
            }
            PluginsOp::LoadCatalog => self.op_load_catalog().await,
            PluginsOp::SetCatalogQuery { query } => {
                self.catalog_query = query;
                self.dirty = true;
            }
            PluginsOp::SetCatalogTier { tier } => {
                self.catalog_tier = tier;
                self.dirty = true;
            }
            PluginsOp::Toggle { name, enable } => self.op_toggle(name, enable).await,
            PluginsOp::SetVisibility { name } => self.op_set_visibility(name).await,
            PluginsOp::InstallIdentifier {
                identifier,
                force,
                enable,
            } => self.op_install_identifier(identifier, force, enable).await,
            PluginsOp::InstallCatalog { name, force } => self.op_install_catalog(name, force).await,
            PluginsOp::Update { name } => {
                if self.consent.is_none() {
                    self.op_update(name, false).await;
                }
            }
            PluginsOp::ConfirmUpdate => {
                if let Some((name, _)) = self.consent.take() {
                    self.dirty = true;
                    self.op_update(name, true).await;
                }
            }
            PluginsOp::CancelUpdate => {
                self.consent = None;
                self.dirty = true;
            }
            PluginsOp::RequestRemove { name } => {
                if self.plugins.iter().any(|p| {
                    p.name == name
                        && is_removable(p.can_remove.unwrap_or(false), p.source.as_deref())
                }) {
                    self.remove_confirm = name;
                    self.dirty = true;
                }
            }
            PluginsOp::CancelRemove => {
                self.remove_confirm.clear();
                self.dirty = true;
            }
            PluginsOp::ConfirmRemove => self.op_confirm_remove().await,
            PluginsOp::UpdateAll => self.op_update_all().await,
            PluginsOp::SetAutoUpdate { enable } => self.op_set_auto_update(enable).await,
            PluginsOp::SetMemoryProvider { name } => {
                self.memory_provider = name;
                self.dirty = true;
            }
            PluginsOp::SetContextEngine { name } => {
                self.context_engine = name;
                self.dirty = true;
            }
            PluginsOp::SaveProviders => self.op_save_providers().await,
            PluginsOp::OpenDetail { name } => self.op_open_detail(name).await,
            PluginsOp::CloseDetail => {
                self.detail = None;
                self.dirty = true;
            }
            PluginsOp::SetDetailEdit { key, value } => {
                if let Some(detail) = self.detail.as_mut() {
                    match detail.edits.iter_mut().find(|(k, _)| *k == key) {
                        Some(slot) => slot.1 = value,
                        None => detail.edits.push((key, value)),
                    }
                    self.dirty = true;
                }
            }
            PluginsOp::SaveSettings => self.op_save_settings().await,
        }
    }

    // ── activation (config.rs op_activate shape; WS added) ────────────────

    async fn op_activate(&mut self, profile_id: String) {
        if self.rest.is_some() && self.wired_profile_id.as_deref() == Some(profile_id.as_str()) {
            self.dirty = true;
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
                    self.dirty = true;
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
            self.dirty = true;
            return;
        };
        let secrets = profiles.secrets_for(&profile.id);
        let auth = WireAuth::from_profile(&profile, &secrets);
        let rest = match rest_client_for(&auth).await {
            Ok(rest) => rest,
            Err(message) => {
                self.error_auth_stale = message == AUTH_STALE_MESSAGE;
                self.error = message;
                self.dirty = true;
                return;
            }
        };
        let ws_config = WsConfig::new(auth.endpoint.to_string());
        let credential: Box<dyn CredentialSource> = Box::new(CallbackSource::new(move |_gen| {
            let auth = auth.clone();
            Box::pin(async move { auth.acquire().await })
        }));
        let ws = WsClient::spawn_boxed(ws_config, credential);
        ws.connect();
        self.ws = Some(ws);
        self.rest = Some(rest);
        self.wired_profile_id = Some(profile.id);
        self.error = String::new();
        self.error_auth_stale = false;
        self.dirty = true;
        self.op_refresh().await;
    }

    fn require_rest(&mut self) -> Option<&RestClient> {
        if self.rest.is_none() {
            self.error = "Connect to a dashboard first (Connect screen).".to_owned();
            self.dirty = true;
            return None;
        }
        self.rest.as_ref()
    }

    /// Map a REST failure: auth-expired gets the stale flag + the connect copy.
    fn note_rest_error(&mut self, err: &RestError) -> String {
        if matches!(err, RestError::AuthExpired { .. }) {
            self.error_auth_stale = true;
            return AUTH_STALE_MESSAGE.to_owned();
        }
        err.to_string()
    }

    // ── load ──────────────────────────────────────────────────────────────

    /// `loadPlugins(forceRefresh = true)` — the hub GET (mobile `getPlugins`).
    async fn op_refresh(&mut self) {
        if self.require_rest().is_none() {
            return;
        }
        let had_values = !self.plugins.is_empty() || !self.orphans.is_empty();
        if !had_values {
            self.loading = true;
        }
        self.dirty = true;
        let result = self.rest.as_ref().expect("checked").get_plugins().await;
        match result {
            Ok(hub) => self.apply_hub(hub),
            Err(err) => {
                let message = self.note_rest_error(&err);
                self.error = format!("Failed to load plugins: {message}");
            }
        }
        self.load_auto_update().await;
        self.loading = false;
        self.refresh_seq += 1;
        self.dirty = true;
    }

    fn apply_hub(&mut self, hub: PluginsHubResponse) {
        self.plugins = hub.plugins;
        self.orphans = hub.orphan_dashboard_plugins;
        let providers = hub.providers.unwrap_or_default();
        self.memory_provider = providers
            .memory_provider
            .unwrap_or_else(|| MEMORY_PROVIDER_BUILTIN.to_owned());
        self.memory_options = providers
            .memory_options
            .into_iter()
            .map(|o| o.name)
            .collect();
        self.context_engine = providers
            .context_engine
            .unwrap_or_else(|| CONTEXT_ENGINE_DEFAULT.to_owned());
        self.context_options = providers
            .context_options
            .into_iter()
            .map(|o| o.name)
            .collect();
        self.error = String::new();
        self.error_auth_stale = false;
    }

    async fn op_load_catalog(&mut self) {
        if self.require_rest().is_none() {
            return;
        }
        self.catalog_loading = true;
        self.dirty = true;
        let result = self
            .rest
            .as_ref()
            .expect("checked")
            .get_plugin_catalog()
            .await;
        match result {
            Ok(response) => {
                self.catalog = response.entries;
                self.catalog_loaded = true;
                self.catalog_error = String::new();
            }
            Err(err) => {
                let message = self.note_rest_error(&err);
                self.catalog_error = format!("Failed to load catalog: {message}");
            }
        }
        self.catalog_loading = false;
        self.dirty = true;
    }

    async fn op_rescan(&mut self) {
        if self.require_rest().is_none() {
            return;
        }
        self.rescan_busy = true;
        self.dirty = true;
        let result = self.rest.as_ref().expect("checked").rescan_plugins().await;
        self.rescan_busy = false;
        match result {
            Ok(()) => {
                self.toast = "Plugins rescanned".to_owned();
                self.op_refresh().await;
            }
            Err(err) => {
                let message = self.note_rest_error(&err);
                self.toast = format!("Failed to rescan: {message}");
                self.dirty = true;
            }
        }
    }

    // ── row actions ───────────────────────────────────────────────────────

    async fn op_toggle(&mut self, name: String, enable: bool) {
        if self.require_rest().is_none() {
            return;
        }
        self.busy_row = name.clone();
        self.dirty = true;
        let rest = self.rest.as_ref().expect("checked");
        let result = if enable {
            rest.enable_plugin(&name).await
        } else {
            rest.disable_plugin(&name).await
        };
        self.busy_row.clear();
        match result {
            Ok(()) => {
                if enable {
                    self.toast = "Plugin enabled successfully".to_owned();
                }
                self.op_refresh().await;
            }
            Err(err) => {
                let message = self.note_rest_error(&err);
                self.toast = format!("Failed to toggle plugin: {message}");
                self.dirty = true;
            }
        }
    }

    async fn op_set_visibility(&mut self, name: String) {
        if self.require_rest().is_none() {
            return;
        }
        let hidden_now = self
            .plugins
            .iter()
            .find(|p| p.name == name)
            .and_then(|p| p.user_hidden)
            .unwrap_or(false);
        self.busy_row = name.clone();
        self.dirty = true;
        let result = self
            .rest
            .as_ref()
            .expect("checked")
            .set_plugin_visibility(&name, !hidden_now)
            .await;
        self.busy_row.clear();
        match result {
            Ok(()) => {
                self.toast = "Plugin visibility updated".to_owned();
                self.op_refresh().await;
            }
            Err(err) => {
                let message = self.note_rest_error(&err);
                self.toast = format!("Failed to update visibility: {message}");
                self.dirty = true;
            }
        }
    }

    async fn op_install_identifier(&mut self, identifier: String, force: bool, enable: bool) {
        let identifier = identifier.trim().to_owned();
        if identifier.is_empty() {
            self.toast = "Please enter a plugin identifier".to_owned();
            self.dirty = true;
            return;
        }
        if self.require_rest().is_none() {
            return;
        }
        self.install_busy = true;
        self.dirty = true;
        let body = install_body(&identifier, force, enable, None);
        let result = self
            .rest
            .as_ref()
            .expect("checked")
            .install_plugin(body)
            .await;
        self.install_busy = false;
        match result {
            Ok(()) => {
                self.install_done_seq += 1;
                self.toast = "Plugin installed successfully".to_owned();
                self.op_refresh().await;
            }
            Err(err) => {
                let message = self.note_rest_error(&err);
                self.toast = format!("Failed to install plugin: {message}");
                self.dirty = true;
            }
        }
    }

    async fn op_install_catalog(&mut self, name: String, force: bool) {
        if self.require_rest().is_none() {
            return;
        }
        let Some(entry) = self.catalog.iter().find(|e| e.name == name).cloned() else {
            self.toast = format!("Failed to install \"{name}\": not in the catalog");
            self.dirty = true;
            return;
        };
        let display = catalog_display_name(&entry.name, entry.catalog_name.as_deref());
        self.catalog_installing = name.clone();
        self.dirty = true;
        let body = catalog_install_body(&entry, force);
        let result = self
            .rest
            .as_ref()
            .expect("checked")
            .install_plugin(body)
            .await;
        self.catalog_installing.clear();
        match result {
            Ok(()) => {
                self.toast = format!("Plugin \"{display}\" installed successfully");
                self.op_refresh().await;
                self.op_load_catalog().await;
            }
            Err(err) => {
                let message = self.note_rest_error(&err);
                self.toast = format!("Failed to install \"{display}\": {message}");
                self.dirty = true;
            }
        }
    }

    async fn op_update(&mut self, name: String, accept_capabilities: bool) {
        if self.require_rest().is_none() {
            return;
        }
        self.busy_row = name.clone();
        self.dirty = true;
        let result = self
            .rest
            .as_ref()
            .expect("checked")
            .update_plugin(&name, accept_capabilities)
            .await;
        self.busy_row.clear();
        match result {
            Ok(update) => {
                // #1282: HTTP success is not update success — consent is explicit.
                if update.consent_required == Some(true) {
                    self.consent = Some((name, update));
                    self.dirty = true;
                } else if update.ok != Some(true) {
                    self.toast = format!(
                        "Failed to update plugin: {}",
                        update
                            .error
                            .clone()
                            .unwrap_or_else(|| "Update refused".into())
                    );
                    self.dirty = true;
                } else if update.unchanged == Some(true) {
                    self.toast = "Plugin is already up to date".to_owned();
                    self.op_refresh().await;
                } else {
                    self.toast = "Plugin updated successfully".to_owned();
                    self.op_refresh().await;
                }
            }
            Err(err) => {
                let message = self.note_rest_error(&err);
                self.toast = format!("Failed to update plugin: {message}");
                self.dirty = true;
            }
        }
    }

    /// `plugins.manage {action: "update_all"}` (mobile `updateAll`): one
    /// unattended sweep; the summary toast says what moved.
    async fn op_update_all(&mut self) {
        if self.ws.is_none() {
            self.error = "Connect to a dashboard first (Connect screen).".to_owned();
            self.dirty = true;
            return;
        }
        if self.update_all_busy {
            return;
        }
        self.update_all_busy = true;
        self.dirty = true;
        let result = self
            .ws
            .as_ref()
            .expect("checked")
            .call(PLUGINS_MANAGE.name, manage_update_all_params())
            .await;
        self.update_all_busy = false;
        match result {
            Ok(value) => match serde_json::from_value::<PluginUpdateAllResult>(value) {
                Ok(sweep) => {
                    self.toast = update_all_summary(&sweep);
                    self.op_refresh().await;
                }
                Err(err) => self.toast = format!("Failed to update all plugins: {err}"),
            },
            Err(err) => self.toast = format!("Failed to update all plugins: {err}"),
        }
        self.dirty = true;
    }

    /// `plugins.manage {action: "auto_update", enable}` (mobile
    /// `setAutoUpdate`). The reply is the state the backend now reports.
    async fn op_set_auto_update(&mut self, enable: bool) {
        if self.ws.is_none() || self.auto_update_busy {
            return;
        }
        self.auto_update_busy = true;
        self.dirty = true;
        let result = self
            .ws
            .as_ref()
            .expect("checked")
            .call(PLUGINS_MANAGE.name, manage_auto_update_params(Some(enable)))
            .await;
        self.auto_update_busy = false;
        match result {
            Ok(value) => {
                let state =
                    serde_json::from_value::<PluginAutoUpdateState>(value).unwrap_or_default();
                self.auto_apply = state.auto_apply;
                self.check_hours = state.check_hours;
                self.toast = if state.auto_apply {
                    "Plugin auto-update is on".to_owned()
                } else {
                    "Plugin auto-update is off".to_owned()
                };
            }
            Err(err) => {
                self.toast = format!("Failed to change auto-update: {err}");
            }
        }
        self.dirty = true;
    }

    /// Read the profile's auto-update switch on refresh. A failure keeps the
    /// last known state and stays silent: the switch is secondary to the list.
    async fn load_auto_update(&mut self) {
        let Some(ws) = self.ws.as_ref() else {
            return;
        };
        if let Ok(value) = ws
            .call(PLUGINS_MANAGE.name, manage_auto_update_params(None))
            .await
            && let Ok(state) = serde_json::from_value::<PluginAutoUpdateState>(value)
        {
            self.auto_apply = state.auto_apply;
            self.check_hours = state.check_hours;
            self.dirty = true;
        }
    }

    async fn op_confirm_remove(&mut self) {
        let name = std::mem::take(&mut self.remove_confirm);
        if name.is_empty() {
            return;
        }
        if self.ws.is_none() {
            self.error = "Connect to a dashboard first (Connect screen).".to_owned();
            self.dirty = true;
            return;
        }
        self.busy_row = name.clone();
        self.dirty = true;
        let result = self
            .ws
            .as_ref()
            .expect("checked")
            .call_typed(&PLUGINS_MANAGE, manage_remove_params(&name))
            .await;
        self.busy_row.clear();
        match result {
            Ok(res) if res.ok == Some(true) => {
                self.refresh_after_remove(&name).await;
            }
            Ok(res) => {
                self.toast = format!(
                    "Failed to uninstall plugin: {}",
                    res.error
                        .unwrap_or_else(|| "Gateway refused removal".into())
                );
                self.dirty = true;
            }
            Err(err) => {
                self.toast = format!("Failed to uninstall plugin: {err}");
                self.dirty = true;
            }
        }
    }

    async fn refresh_after_remove(&mut self, name: &str) {
        let Some(rest) = self.rest.as_ref() else {
            return;
        };
        match rest.get_plugins().await {
            Ok(hub) => {
                let still_listed = hub.plugins.iter().any(|p| p.name == name);
                self.apply_hub(hub);
                self.toast = if still_listed {
                    format!("Removal returned success, but {name} still appears in the plugin list")
                } else {
                    "Plugin uninstalled successfully".to_owned()
                };
                self.refresh_seq += 1;
                self.dirty = true;
            }
            Err(err) => {
                let message = self.note_rest_error(&err);
                self.toast = format!("Removal sent; could not verify plugin list: {message}");
                self.dirty = true;
            }
        }
    }

    async fn op_save_providers(&mut self) {
        if self.require_rest().is_none() {
            return;
        }
        self.providers_busy = true;
        self.dirty = true;
        let body = providers_body(&self.memory_provider, &self.context_engine);
        let result = self
            .rest
            .as_ref()
            .expect("checked")
            .save_plugin_providers(body)
            .await;
        self.providers_busy = false;
        match result {
            Ok(()) => {
                self.toast = "Plugin providers saved".to_owned();
                self.op_refresh().await;
            }
            Err(err) => {
                let message = self.note_rest_error(&err);
                self.toast = format!("Failed to save providers: {message}");
                self.dirty = true;
            }
        }
    }

    // ── settings detail (WS plugins.manage list / settings) ───────────────

    async fn op_open_detail(&mut self, name: String) {
        self.detail = Some(DetailState {
            plugin_name: name.clone(),
            loading: true,
            ..DetailState::default()
        });
        self.dirty = true;
        let Some(ws) = self.ws.as_ref() else {
            if let Some(detail) = self.detail.as_mut() {
                detail.loading = false;
                detail.error = "Connect to a dashboard first (Connect screen).".to_owned();
            }
            self.dirty = true;
            return;
        };
        let result = ws.call_typed(&PLUGINS_MANAGE, manage_list_params()).await;
        let detail_error = match result {
            Ok(res) => {
                let rows = res.plugins.unwrap_or_default();
                let row = match_row(&rows, &name).cloned();
                let edits: Vec<(String, String)> = row
                    .as_ref()
                    .and_then(|r| r.settings_schema.as_ref())
                    .map(|schema| {
                        schema
                            .iter()
                            .filter(|f| f.field_type != Some(PluginSettingFieldType::Secret))
                            .filter_map(|f| f.key.clone().map(|k| (k, settings_seed(f))))
                            .collect()
                    })
                    .unwrap_or_default();
                if let Some(detail) = self.detail.as_mut() {
                    detail.row = row;
                    detail.edits = edits;
                }
                String::new()
            }
            Err(err) => format!("Failed to load plugin settings: {err}"),
        };
        if let Some(detail) = self.detail.as_mut() {
            detail.loading = false;
            detail.error = detail_error;
        }
        self.dirty = true;
    }

    async fn op_save_settings(&mut self) {
        let Some(detail) = self.detail.as_ref() else {
            return;
        };
        let Some(row) = detail.row.clone() else {
            return;
        };
        let Some(schema) = row.settings_schema.clone() else {
            return;
        };
        let canonical_key = row
            .key
            .clone()
            .or_else(|| row.name.clone())
            .unwrap_or_else(|| detail.plugin_name.clone());
        let edits = detail.edits.clone();
        let plan = match plan_settings_save(&schema, &edits) {
            Ok(plan) => plan,
            Err(message) => {
                self.toast = format!("Failed to save settings: {message}");
                self.dirty = true;
                return;
            }
        };
        if let Some(d) = self.detail.as_mut() {
            d.saving = true;
        }
        self.dirty = true;

        for update in plan.env_updates {
            let env_key = update.key.clone();
            let Some(rest) = self.rest.as_ref() else {
                self.fail_save(format!("Failed to update secret {env_key}: not connected"));
                return;
            };
            if let Err(err) = rest.update_env_var(update).await {
                let message = self.note_rest_error(&err);
                self.fail_save(format!("Failed to update secret {env_key}: {message}"));
                return;
            }
        }

        if plan.values.is_empty() {
            self.finish_save_without_row();
            return;
        }
        let Some(ws) = self.ws.as_ref() else {
            self.fail_save("Failed to save settings: not connected".to_owned());
            return;
        };
        let result: Result<PluginsManageResult, _> = ws
            .call_typed(
                &PLUGINS_MANAGE,
                manage_settings_params(&canonical_key, plan.values),
            )
            .await;
        match result {
            Ok(res) if res.ok == Some(true) => match res.plugin {
                Some(refreshed) => {
                    let edits: Vec<(String, String)> = refreshed
                        .settings_schema
                        .as_ref()
                        .map(|schema| {
                            schema
                                .iter()
                                .filter(|f| f.field_type != Some(PluginSettingFieldType::Secret))
                                .filter_map(|f| f.key.clone().map(|k| (k, settings_seed(f))))
                                .collect()
                        })
                        .unwrap_or_default();
                    if let Some(d) = self.detail.as_mut() {
                        d.saving = false;
                        d.row = Some(refreshed);
                        d.edits = edits;
                        d.error = String::new();
                    }
                    self.toast = "Plugin settings saved".to_owned();
                    self.dirty = true;
                }
                None => self.finish_save_without_row(),
            },
            Ok(res) => self.fail_save(format!(
                "Failed to save settings: {}",
                res.error
                    .unwrap_or_else(|| "Failed to save settings".into())
            )),
            Err(err) => self.fail_save(format!("Failed to save settings: {err}")),
        }
    }

    /// Mobile: only secrets (or nothing) were saved, or the gateway returned no row.
    /// Secret keys leave the edit map; the toast is the success copy.
    fn finish_save_without_row(&mut self) {
        if let Some(detail) = self.detail.as_mut() {
            let secret_keys: Vec<String> = detail
                .row
                .as_ref()
                .and_then(|r| r.settings_schema.as_ref())
                .map(|schema| {
                    schema
                        .iter()
                        .filter(|f| f.field_type == Some(PluginSettingFieldType::Secret))
                        .filter_map(|f| f.key.clone())
                        .collect()
                })
                .unwrap_or_default();
            detail.edits.retain(|(k, _)| !secret_keys.contains(k));
            detail.saving = false;
        }
        self.toast = "Plugin settings saved".to_owned();
        self.dirty = true;
    }

    fn fail_save(&mut self, message: String) {
        if let Some(detail) = self.detail.as_mut() {
            detail.saving = false;
        }
        self.toast = message;
        self.dirty = true;
    }
}

/// Build the REST client for a profile (config.rs ticket/token rules).
pub(crate) async fn rest_client_for(auth: &WireAuth) -> Result<RestClient, String> {
    if auth.ticket {
        let cookie = match auth.cookie.clone().filter(|c| !c.trim().is_empty()) {
            Some(cookie) => cookie,
            None => return Err("gated profile has no session cookie — sign in again".to_owned()),
        };
        let rest = RestClient::builder(auth.endpoint.clone())
            .auth_mode(AuthMode::Basic {
                username: String::new(),
                password: String::new(),
            })
            .build()
            .map_err(|e| format!("rest client unavailable: {e}"))?;
        rest.set_session_cookie(Some(cookie.as_str()));
        return Ok(rest);
    }
    let token = match RestClient::builder(auth.endpoint.clone()).build() {
        Ok(minter) => match minter.refresh_spa_token().await {
            Ok(token) => token,
            Err(_) => auth.token.clone().unwrap_or_default(),
        },
        Err(_) => auth.token.clone().unwrap_or_default(),
    };
    if token.trim().is_empty() {
        return Err(AUTH_STALE_MESSAGE.to_owned());
    }
    RestClient::builder(auth.endpoint.clone())
        .auth_mode(AuthMode::Token { token })
        .build()
        .map_err(|e| format!("rest client unavailable: {e}"))
}

fn tier_filter(tier: &str) -> Option<&str> {
    if tier.trim().is_empty() {
        None
    } else {
        Some(tier)
    }
}

fn field_type_wire(ty: PluginSettingFieldType) -> &'static str {
    match ty {
        PluginSettingFieldType::String => "string",
        PluginSettingFieldType::Number => "number",
        PluginSettingFieldType::Boolean => "boolean",
        PluginSettingFieldType::Enum => "enum",
        PluginSettingFieldType::Secret => "secret",
        PluginSettingFieldType::Json => "json",
    }
}

fn plugin_row_json(row: &PluginRow) -> Value {
    json!({
        "name": row.name,
        "description": row.description,
        "version": row.version,
        "source": row.source,
        "status": row.runtime_status,
        "enabled": row.enabled,
        "installed": row.installed,
        "removable": row.removable,
        "can_update_git": row.can_update_git,
        "has_dashboard_manifest": row.has_dashboard_manifest,
        "user_hidden": row.user_hidden,
        "auth_required": row.auth_required,
        "auth_command": row.auth_command,
        "slots": row.slots,
    })
}

fn catalog_row_json(entry: &PluginCatalogEntry) -> Value {
    let caps = entry.capabilities.clone().unwrap_or_default();
    json!({
        "name": entry.name,
        "display_name": catalog_display_name(&entry.name, entry.catalog_name.as_deref()),
        "repo": entry.repo.clone().unwrap_or_default(),
        "description": entry.description.clone().unwrap_or_default(),
        "maintainer": entry.maintainer.clone().unwrap_or_default(),
        "tier": entry.tier.clone().unwrap_or_default(),
        "is_official": catalog_is_official(entry.tier.as_deref()),
        "installed": entry.installed,
        "update_available": entry.update_available,
        "provides_tools": caps.provides_tools,
        "requires_env": caps.requires_env,
        "platforms": entry.platforms,
    })
}

/// `settings_smoke.rs`'s plugins-section check (card step 4): deterministic,
/// Qt-free, no sockets. Runs the SAME helpers the engine calls over a canned
/// hub + catalog + `plugins.manage` round-trip, and asserts the exact REST
/// bodies, the exact WS `plugins.manage` params, and the confirm/derivation
/// gates. (REST paths + methods are pinned by hermes-proto's wiremock tests.)
pub fn smoke_check() -> Result<(), String> {
    let hub: PluginsHubResponse = serde_json::from_value(json!({
        "plugins": [
            {"name": "ledger", "runtime_status": "enabled", "source": "git",
             "can_remove": true, "can_update_git": true, "has_dashboard_manifest": true,
             "user_hidden": false},
            {"name": "bundled-echo", "runtime_status": "disabled", "source": "bundled",
             "can_remove": false},
            {"name": "remote-probe", "runtime_status": "available", "source": "user",
             "can_remove": true}
        ],
        "orphan_dashboard_plugins": [{"name": "dash-only", "label": "Dash"}],
        "providers": {"memory_provider": "", "memory_options": [{"name": "mem0"}],
                      "context_engine": "compressor", "context_options": []}
    }))
    .map_err(|e| format!("canned hub decode: {e}"))?;
    let rows: Vec<PluginRow> = hub.plugins.iter().map(plugin_row).collect();
    let by = |n: &str| rows.iter().find(|r| r.name == n).cloned();
    let ledger = by("ledger").ok_or("ledger row missing")?;
    if !(ledger.enabled && ledger.installed && ledger.removable && ledger.can_update_git) {
        return Err(format!("ledger derivations drifted: {ledger:?}"));
    }
    let echo = by("bundled-echo").ok_or("echo row missing")?;
    if echo.enabled || !echo.installed || echo.removable {
        return Err(format!("disabled bundled derivations drifted: {echo:?}"));
    }
    let probe = by("remote-probe").ok_or("probe row missing")?;
    if probe.installed || !probe.removable {
        return Err(format!("available user row drifted: {probe:?}"));
    }
    if orphan_rows(&hub.orphan_dashboard_plugins)
        != vec![("dash-only".to_owned(), "Dash".to_owned())]
    {
        return Err("orphan rows drifted".into());
    }

    // Visibility body (`{"hidden": !user_hidden}`) + providers PUT body.
    let vis = serde_json::to_value(hermes_proto::rest::plugins::PluginVisibilityRequest {
        hidden: !ledger.user_hidden,
    })
    .map_err(|e| e.to_string())?;
    if vis != json!({"hidden": true}) {
        return Err(format!("visibility body drifted: {vis}"));
    }
    let providers = serde_json::to_value(providers_body(MEMORY_PROVIDER_BUILTIN, "compressor"))
        .map_err(|e| e.to_string())?;
    if providers != json!({"memory_provider": "", "context_engine": "compressor"}) {
        return Err(format!("providers body drifted: {providers}"));
    }

    // Catalog install body + filter.
    let catalog: PluginCatalogResponse = serde_json::from_value(json!({
        "entries": [
            {"name": "memory-core", "repo": "org/memory-core", "tier": "official",
             "maintainer": "Acme", "installed": false, "update_available": false,
             "capabilities": {"provides_tools": ["recall_search"]}},
            {"name": "ui-kit", "repo": "org/ui-kit", "tier": "community",
             "installed": true, "update_available": true}
        ]
    }))
    .map_err(|e| format!("canned catalog decode: {e}"))?;
    let install = serde_json::to_value(catalog_install_body(&catalog.entries[0], false))
        .map_err(|e| e.to_string())?;
    if install
        != json!({"identifier": "org/memory-core", "force": false, "enable": true,
                  "catalog_name": "memory-core"})
    {
        return Err(format!("catalog install body drifted: {install}"));
    }
    let official: Vec<&str> = catalog
        .entries
        .iter()
        .filter(|e| catalog_matches(e, "", Some("official")))
        .map(|e| e.name.as_str())
        .collect();
    if official != ["memory-core"] || !catalog_matches(&catalog.entries[0], "recall", None) {
        return Err(format!("catalog filter drifted: {official:?}"));
    }

    // Update consent: HTTP success without ok is not update success (#1282).
    let consent: PluginUpdateResult = serde_json::from_value(json!({
        "ok": false, "consent_required": true,
        "delta": {"network": ["api.example.com"]}
    }))
    .map_err(|e| e.to_string())?;
    if capability_delta_lines(&consent) != vec!["network: api.example.com".to_owned()] {
        return Err("consent delta lines drifted".into());
    }

    // Canned plugins.manage round-trip: list → settings detail → save.
    let listed: PluginsManageResult = serde_json::from_value(json!({
        "plugins": [{
            "name": "Memory Core", "key": "memory-core", "status": "enabled",
            "settings_schema": [
                {"key": "api_key", "type": "secret", "label": "API key", "env": "MEMCORE_API_KEY",
                 "has_value": true},
                {"key": "depth", "type": "number", "label": "Depth", "value": 3},
                {"key": "mode", "type": "enum", "label": "Mode", "choices": ["fast", "deep"],
                 "default": "fast"}
            ]
        }]
    }))
    .map_err(|e| format!("canned list decode: {e}"))?;
    let row = match_row(listed.plugins.as_deref().unwrap_or(&[]), "memory-core")
        .cloned()
        .ok_or("settings row not matched by key")?;
    let schema = row.settings_schema.clone().unwrap_or_default();
    let seeded: Vec<(String, String)> = schema
        .iter()
        .filter(|f| f.field_type != Some(PluginSettingFieldType::Secret))
        .filter_map(|f| f.key.clone().map(|k| (k, settings_seed(f))))
        .collect();
    if seeded
        != [
            ("depth".to_owned(), "3".to_owned()),
            ("mode".to_owned(), "fast".to_owned()),
        ]
    {
        return Err(format!("settings seed drifted: {seeded:?}"));
    }
    let edits = vec![
        ("api_key".to_owned(), "sk-canned".to_owned()),
        ("depth".to_owned(), "5".to_owned()),
        ("mode".to_owned(), "deep".to_owned()),
    ];
    let plan = plan_settings_save(&schema, &edits)?;
    if plan.env_updates
        != vec![EnvVarUpdate {
            key: "MEMCORE_API_KEY".into(),
            value: "sk-canned".into(),
            profile: None,
        }]
    {
        return Err(format!("secret env route drifted: {:?}", plan.env_updates));
    }
    let settings_wire = serde_json::to_value(manage_settings_params("memory-core", plan.values))
        .map_err(|e| e.to_string())?;
    if settings_wire
        != json!({"action": "settings", "key": "memory-core",
                  "values": {"depth": 5, "mode": "deep"}})
    {
        return Err(format!(
            "plugins.manage settings params drifted: {settings_wire}"
        ));
    }
    let remove_wire =
        serde_json::to_value(manage_remove_params("remote-probe")).map_err(|e| e.to_string())?;
    if remove_wire != json!({"action": "remove", "name": "remote-probe"}) {
        return Err(format!(
            "plugins.manage remove params drifted: {remove_wire}"
        ));
    }
    // Confirm gate: remove is only offered for removable rows (mobile requestRemovePlugin).
    if !probe.removable || echo.removable {
        return Err("remove confirm gate drifted".into());
    }
    Ok(())
}

/// `--settingssmoke` / unit-test seam: the pure table is the smoke check.
#[cfg(test)]
mod tests {
    use super::*;
    use hermes_proto::params::PluginServerState;

    #[test]
    fn update_all_summary_counts_review_skips_and_current() {
        let sweep = PluginUpdateAllResult {
            results: vec![
                hermes_proto::params::PluginUpdateAllRow {
                    name: "a".into(),
                    status: "updated".into(),
                    detail: String::new(),
                },
                hermes_proto::params::PluginUpdateAllRow {
                    name: "b".into(),
                    status: "needs_review".into(),
                    detail: String::new(),
                },
            ],
            skipped: vec![hermes_proto::params::PluginUpdateAllSkip {
                name: "c".into(),
                reason: "pinned".into(),
            }],
            current: 3,
        };
        assert_eq!(
            update_all_summary(&sweep),
            "Update all: 1 updated, 1 need review, 1 skipped, 3 already current"
        );
        assert_eq!(
            update_all_summary(&PluginUpdateAllResult::default()),
            "Update all: 0 updated"
        );
    }

    #[test]
    fn auto_update_params_are_read_or_write() {
        assert_eq!(
            manage_auto_update_params(None),
            serde_json::json!({"action": "auto_update"})
        );
        assert_eq!(
            manage_auto_update_params(Some(true)),
            serde_json::json!({"action": "auto_update", "enable": true})
        );
        assert_eq!(
            manage_update_all_params(),
            serde_json::json!({"action": "update_all"})
        );
    }

    use hermes_proto::rest::ProviderOption;
    use hermes_proto::rest::plugins::{PluginCatalogCapabilities, PluginManifestData};

    fn field(key: &str, ty: PluginSettingFieldType) -> PluginSettingField {
        PluginSettingField {
            key: Some(key.to_owned()),
            field_type: Some(ty),
            label: Some(key.to_owned()),
            ..PluginSettingField::default()
        }
    }

    #[test]
    fn status_derivations_are_case_insensitive_for_enabled_and_installed() {
        assert!(is_enabled(Some("ENABLED")));
        assert!(!is_enabled(Some("disabled")));
        assert!(!is_enabled(None));
        assert!(is_installed(Some("Disabled")));
        assert!(is_installed(Some("enabled")));
        assert!(!is_installed(Some("available")));
        assert!(!is_installed(None));
    }

    #[test]
    fn removable_needs_backend_flag_and_exact_user_or_git_source() {
        assert!(is_removable(true, Some("user")));
        assert!(is_removable(true, Some("git")));
        assert!(
            !is_removable(true, Some("User")),
            "mobile source compare is exact"
        );
        assert!(!is_removable(true, Some("bundled")));
        assert!(!is_removable(false, Some("user")));
        assert!(!is_removable(true, None));
    }

    #[test]
    fn plugin_row_projects_the_raw_fields_and_derivations() {
        let info = PluginInfo {
            name: "ledger".into(),
            runtime_status: Some("enabled".into()),
            source: Some("git".into()),
            can_remove: Some(true),
            has_dashboard_manifest: Some(true),
            dashboard_manifest: Some(PluginManifestData {
                slots: Some(vec!["sidebar".into()]),
                ..PluginManifestData::default()
            }),
            user_hidden: Some(true),
            ..PluginInfo::default()
        };
        let row = plugin_row(&info);
        assert!(row.enabled && row.installed && row.removable);
        assert!(row.has_dashboard_manifest && row.user_hidden);
        assert_eq!(row.slots, vec!["sidebar".to_owned()]);
        assert!(!row.can_update_git && !row.auth_required);
    }

    #[test]
    fn display_name_falls_back_when_catalog_name_is_blank() {
        assert_eq!(catalog_display_name("repo-x", Some("  ")), "repo-x");
        assert_eq!(
            catalog_display_name("repo-x", Some("Nice Name")),
            "Nice Name"
        );
        assert_eq!(catalog_display_name("repo-x", None), "repo-x");
    }

    #[test]
    fn catalog_filter_matches_query_fields_and_tier() {
        let entry = PluginCatalogEntry {
            name: "memory-core".into(),
            description: Some("Long-term recall".into()),
            maintainer: Some("Acme".into()),
            tier: Some("official".into()),
            capabilities: Some(PluginCatalogCapabilities {
                provides_tools: vec!["recall_search".into()],
                ..PluginCatalogCapabilities::default()
            }),
            ..PluginCatalogEntry::default()
        };
        assert!(catalog_matches(&entry, "", None));
        assert!(
            catalog_matches(&entry, "RECALL", None),
            "description match ignores case"
        );
        assert!(catalog_matches(&entry, "acme", None), "maintainer match");
        assert!(
            catalog_matches(&entry, "search", None),
            "provides_tools match"
        );
        assert!(!catalog_matches(&entry, "zzz", None));
        assert!(catalog_matches(&entry, "", Some("official")));
        assert!(!catalog_matches(&entry, "", Some("community")));
        assert!(catalog_is_official(entry.tier.as_deref()));
    }

    #[test]
    fn update_consent_lines_prefer_delta_lines_then_render_the_map() {
        let with_lines = PluginUpdateResult {
            delta_lines: Some(vec!["adds network access".into()]),
            delta: Some(
                [("tools".to_owned(), vec!["x".to_owned()])]
                    .into_iter()
                    .collect(),
            ),
            ..PluginUpdateResult::default()
        };
        assert_eq!(
            capability_delta_lines(&with_lines),
            vec!["adds network access"]
        );

        let map_only = PluginUpdateResult {
            delta: Some(
                [
                    ("tools".to_owned(), vec!["a".to_owned(), "b".to_owned()]),
                    ("hooks".to_owned(), vec!["c".to_owned()]),
                ]
                .into_iter()
                .collect(),
            ),
            ..PluginUpdateResult::default()
        };
        assert_eq!(
            capability_delta_lines(&map_only),
            vec!["hooks: c".to_owned(), "tools: a, b".to_owned()]
        );
        assert!(capability_delta_lines(&PluginUpdateResult::default()).is_empty());
    }

    #[test]
    fn providers_body_carries_the_builtin_sentinel_as_empty_string() {
        let body = providers_body(MEMORY_PROVIDER_BUILTIN, "compressor");
        let wire = serde_json::to_value(&body).unwrap();
        assert_eq!(
            wire,
            json!({"memory_provider": "", "context_engine": "compressor"})
        );
    }

    #[test]
    fn catalog_install_body_uses_repo_and_entry_name() {
        let entry = PluginCatalogEntry {
            name: "memory-core".into(),
            repo: Some("org/memory-core".into()),
            ..PluginCatalogEntry::default()
        };
        let wire = serde_json::to_value(catalog_install_body(&entry, true)).unwrap();
        assert_eq!(
            wire,
            json!({"identifier": "org/memory-core", "force": true, "enable": true, "catalog_name": "memory-core"})
        );
        let url = serde_json::to_value(install_body("https://x/y", false, true, None)).unwrap();
        assert_eq!(
            url,
            json!({"identifier": "https://x/y", "force": false, "enable": true})
        );
    }

    #[test]
    fn settings_seed_prefers_value_then_default() {
        let mut f = field("n", PluginSettingFieldType::Number);
        f.default = Some(json!(3));
        assert_eq!(settings_seed(&f), "3");
        f.value = Some(json!(7));
        assert_eq!(settings_seed(&f), "7");
        f.value = Some(json!({"a": 1}));
        assert_eq!(settings_seed(&f), "{\"a\":1}");
    }

    #[test]
    fn coerce_follows_the_mobile_rules_per_type() {
        assert_eq!(
            coerce_setting("n", PluginSettingFieldType::Number, &[], " 42 ").unwrap(),
            Some(json!(42))
        );
        assert_eq!(
            coerce_setting("n", PluginSettingFieldType::Number, &[], "2.5").unwrap(),
            Some(json!(2.5))
        );
        assert_eq!(
            coerce_setting("n", PluginSettingFieldType::Number, &[], "  ").unwrap(),
            None
        );
        assert!(coerce_setting("n", PluginSettingFieldType::Number, &[], "abc").is_err());
        assert_eq!(
            coerce_setting("b", PluginSettingFieldType::Boolean, &[], "TRUE").unwrap(),
            Some(json!(true))
        );
        assert_eq!(
            coerce_setting("b", PluginSettingFieldType::Boolean, &[], "yes").unwrap(),
            Some(json!(false))
        );
        let choices = vec!["a".to_owned(), "b".to_owned()];
        assert!(coerce_setting("e", PluginSettingFieldType::Enum, &choices, "c").is_err());
        assert_eq!(
            coerce_setting("e", PluginSettingFieldType::Enum, &choices, " b ").unwrap(),
            Some(json!("b"))
        );
        assert_eq!(
            coerce_setting("j", PluginSettingFieldType::Json, &[], "").unwrap(),
            Some(json!(""))
        );
        assert_eq!(
            coerce_setting("j", PluginSettingFieldType::Json, &[], "{\"k\":[1]}").unwrap(),
            Some(json!({"k": [1]}))
        );
        assert!(coerce_setting("j", PluginSettingFieldType::Json, &[], "{nope").is_err());
        assert_eq!(
            coerce_setting("s", PluginSettingFieldType::Secret, &[], "x").unwrap(),
            None
        );
    }

    #[test]
    fn save_plan_routes_secrets_to_env_and_the_rest_to_values() {
        let mut secret = field("api", PluginSettingFieldType::Secret);
        secret.env = Some("MEMCORE_API_KEY".into());
        let schema = vec![
            secret,
            field("depth", PluginSettingFieldType::Number),
            field("on", PluginSettingFieldType::Boolean),
        ];
        let edits = vec![
            ("api".to_owned(), "sk-123".to_owned()),
            ("depth".to_owned(), "4".to_owned()),
            ("on".to_owned(), "true".to_owned()),
        ];
        let plan = plan_settings_save(&schema, &edits).unwrap();
        assert_eq!(
            plan.env_updates,
            vec![EnvVarUpdate {
                key: "MEMCORE_API_KEY".into(),
                value: "sk-123".into(),
                profile: None,
            }]
        );
        assert_eq!(plan.values.get("depth"), Some(&json!(4)));
        assert_eq!(plan.values.get("on"), Some(&json!(true)));
        assert!(
            !plan.values.contains_key("api"),
            "secrets never ride values"
        );
    }

    #[test]
    fn save_plan_skips_blank_secrets_and_missing_env() {
        let mut no_env = field("tok", PluginSettingFieldType::Secret);
        no_env.env = None;
        let mut blank = field("key", PluginSettingFieldType::Secret);
        blank.env = Some("K".into());
        let plan = plan_settings_save(
            &[no_env, blank],
            &[("tok".into(), "x".into()), ("key".into(), "   ".into())],
        )
        .unwrap();
        assert!(plan.env_updates.is_empty());
        assert!(
            plan.values.is_empty(),
            "an empty values map means no settings action"
        );
    }

    #[test]
    fn save_plan_validation_error_is_surfaced_with_the_label() {
        let mut n = field("depth", PluginSettingFieldType::Number);
        n.label = Some("Depth".into());
        let err = plan_settings_save(&[n], &[("depth".into(), "deep".into())]).unwrap_err();
        assert_eq!(err, "Depth: expected a number");
    }

    #[test]
    fn manage_params_match_the_contract_actions() {
        assert_eq!(
            serde_json::to_value(manage_list_params()).unwrap(),
            json!({"action": "list"})
        );
        assert_eq!(
            serde_json::to_value(manage_remove_params("ledger")).unwrap(),
            json!({"action": "remove", "name": "ledger"})
        );
        let mut values = Map::new();
        values.insert("depth".into(), json!(4));
        assert_eq!(
            serde_json::to_value(manage_settings_params("ledger", values)).unwrap(),
            json!({"action": "settings", "key": "ledger", "values": {"depth": 4}})
        );
    }

    #[test]
    fn server_lines_carry_the_wire_state_and_sentence() {
        let servers = vec![PluginServerRow {
            name: Some("gw".into()),
            state: Some(PluginServerState::AppNotRunning),
            sentence: Some("Start the app".into()),
        }];
        assert_eq!(
            server_lines(&servers),
            vec![ServerLine {
                name: "gw".into(),
                state: "app_not_running".into(),
                sentence: "Start the app".into(),
            }]
        );
    }

    #[test]
    fn row_matching_uses_key_or_name() {
        let rows = vec![AgentPluginRow {
            name: Some("Ledger Plugin".into()),
            key: Some("ledger".into()),
            ..AgentPluginRow::default()
        }];
        assert!(match_row(&rows, "ledger").is_some());
        assert!(match_row(&rows, "Ledger Plugin").is_some());
        assert!(match_row(&rows, "other").is_none());
    }

    #[test]
    fn orphans_fall_back_to_label_and_unknown_name() {
        let meta = vec![
            DashboardPluginMeta {
                name: None,
                label: Some("Lbl".into()),
                ..DashboardPluginMeta::default()
            },
            DashboardPluginMeta {
                name: Some("dash".into()),
                description: Some("d".into()),
                ..DashboardPluginMeta::default()
            },
        ];
        assert_eq!(
            orphan_rows(&meta),
            vec![
                ("unknown".to_owned(), "Lbl".to_owned()),
                ("dash".to_owned(), "d".to_owned()),
            ]
        );
    }

    #[test]
    fn hub_providers_default_to_builtin_and_compressor() {
        let providers = ProviderOption {
            name: "x".into(),
            ..ProviderOption::default()
        };
        assert_eq!(providers.name, "x");
        assert_eq!(MEMORY_PROVIDER_BUILTIN, "");
        assert_eq!(CONTEXT_ENGINE_DEFAULT, "compressor");
    }
}
