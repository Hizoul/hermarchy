//! REST plugins client (E3.3): `api/dashboard/plugins*` (installed list +
//! catalog + rescan + visibility), `api/dashboard/agent-plugins*` (install /
//! update / enable / disable) and `api/dashboard/plugin-providers`. Mobile
//! surface `data/remote/HermesApiService.kt:680-717`, call sites in
//! `ui/plugins/PluginsViewModel.kt`; the verbatim table + derivations live in
//! `docs/protocol-notes.md` §"Skills + plugins typed surface".
//!
//! IMPORTANT: `GET api/dashboard/plugins/hub` (a hub-sounding path) IS the
//! INSTALLED-plugins list on mobile — never add a second "installed" endpoint.
//! Uninstall is NOT on this REST surface: mobile removes plugins over the WS
//! `plugins.manage` `action: "remove"` (typed in `src/params.rs`).
//!
//! Models are field-for-field ports of mobile `data/model/PluginInfo.kt`
//! (the batch catalog/provider models live in the same file); the REST JSON
//! uses the SnakeCase naming strategy so the Kotlin camelCase properties are
//! snake_case wire keys. Mobile's DERIVED `enabled`/`installed`/`removable`
//! views are deliberately NOT ported here — engine pure fns in the plugins
//! card; these structs keep the raw fields (card rule), as is
//! `PluginUpdateResult`'s `capabilityDelta` view.
//!
//! NO change-push events exist for plugins either: callers re-list after
//! each completed action (`loadPlugins(forceRefresh = true)` parity).

use serde::{Deserialize, Serialize};

use crate::rest::{RestClient, RestError};

/// One installed plugin (mobile `data/model/PluginInfo.kt` fields, RAW only
/// and all-`Option` per the card's field list — mobile's non-null-with-
/// `false`-default booleans keep their raw presence here, the ENGINE's
/// derivations `.unwrap_or(false)`, protocol-notes): `name` required.
/// Derivations recorded for the plugin engine card
/// (protocol-notes): `enabled = runtime_status == "enabled" (ignoreCase)`,
/// `installed = runtime_status in {"enabled","disabled"} (ignoreCase)`,
/// `removable = can_remove && (source == "user" || source == "git")`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PluginInfo {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_dashboard_manifest: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dashboard_manifest: Option<PluginManifestData>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_remove: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_update_git: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_required: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_hidden: Option<bool>,
}

/// A dashboard plugin's web-UI manifest (mobile `PluginManifestData`
/// field-for-field).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PluginManifestData {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab: Option<PluginTabInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slots: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub css: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_api: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// Dashboard tab registration inside a manifest (mobile `PluginTabInfo`
/// field-for-field); `override` is a Rust keyword → `tab_override`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PluginTabInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<String>,
    #[serde(default, rename = "override", skip_serializing_if = "Option::is_none")]
    pub tab_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
}

/// An orphan dashboard-plugin meta row (mobile `DashboardPluginMeta`
/// field-for-field): a dashboard manifest whose plugin directory vanished.
/// Mobile maps these into synthetic `PluginInfo` rows in the ViewModel —
/// the desktop keeps them as their own struct.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DashboardPluginMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab: Option<PluginTabInfo>,
}

/// One configurable provider (mobile `ProviderOption` field-for-field):
/// `name` required.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ProviderOption {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Provider selection payloads riding `api/dashboard/plugins/hub` (mobile
/// `PluginsHubProviders` field-for-field): the memory provider + the
/// context engine with their option lists (def `[]`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PluginsHubProviders {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_provider: Option<String>,
    #[serde(default)]
    pub memory_options: Vec<ProviderOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_engine: Option<String>,
    #[serde(default)]
    pub context_options: Vec<ProviderOption>,
}

/// `GET api/dashboard/plugins/hub` response (mobile `PluginsHubResponse`
/// field-for-field): `plugins` required; orphans (def `[]`) + the
/// provider payload (null when the dashboard carries no provider config).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PluginsHubResponse {
    pub plugins: Vec<PluginInfo>,
    #[serde(default)]
    pub orphan_dashboard_plugins: Vec<DashboardPluginMeta>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub providers: Option<PluginsHubProviders>,
}

/// A catalog entry's capability surface (mobile
/// `PluginCatalogCapabilities` field-for-field): each list defaults `[]`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PluginCatalogCapabilities {
    #[serde(default)]
    pub provides_tools: Vec<String>,
    #[serde(default)]
    pub provides_hooks: Vec<String>,
    #[serde(default)]
    pub provides_middleware: Vec<String>,
    #[serde(default)]
    pub requires_env: Vec<String>,
}

/// One removed-catalog notice (mobile `PluginCatalogRemovedEntry`
/// field-for-field; everything optional).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PluginCatalogRemovedEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
}

/// One catalog row (mobile `PluginCatalogEntry` field-for-field): `name`
/// required. Derived views recorded for the engine card (protocol-notes):
/// `displayName = catalog_name(blank → name)`,
/// `isOfficial = tier == "official" (ignoreCase)`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PluginCatalogEntry {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha_short: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maintainer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires_hermes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subdir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docs_url: Option<String>,
    #[serde(default)]
    pub platforms: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<PluginCatalogCapabilities>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability_summary: Option<String>,
    /// mobile `Boolean = false` (non-null with default): a missing key
    /// decodes as `false`, exactly kotlinx.
    #[serde(default)]
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_sha: Option<String>,
    /// Same mobile non-null-with-default decode as `installed`.
    #[serde(default)]
    pub update_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_status: Option<String>,
}

/// `GET api/dashboard/plugins/catalog` response (mobile
/// `PluginCatalogResponse` field-for-field).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PluginCatalogResponse {
    #[serde(default)]
    pub entries: Vec<PluginCatalogEntry>,
    #[serde(default)]
    pub removed: Vec<PluginCatalogRemovedEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated_at: Option<String>,
}

/// `POST api/dashboard/agent-plugins/install` body (mobile
/// `AgentPluginInstallBody` field-for-field, kotlinx `encodeDefaults = false`
/// parity — None ≡ the member's default, keys appear only when set).
/// Both mobile call shapes: URL install sends `identifier` (+ force/enable
/// toggles, NO catalog_name); catalog install sends `identifier =
/// entry.repo`, `catalog_name = entry.name` (the ENTRY name is the catalog
/// key), `force`, and `enable` stays the default `true` (key omitted).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AgentPluginInstallBody {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identifier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_name: Option<String>,
    /// Mobile `ref` member (keyword in Rust): wire key `ref` via the rename.
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
}

/// `POST api/dashboard/agent-plugins/{name}/update` body (mobile
/// `PluginUpdateRequest` field-for-field): the bool is ALWAYS sent —
/// `false` for the first attempt, `true` only for the explicit consent
/// retry (#1282: HTTP success ≠ update success; `consent_required` gates
/// the retry, nothing changes until it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginUpdateRequest {
    pub accept_capabilities: bool,
}

/// `POST api/dashboard/agent-plugins/{name}/update` response (mobile
/// `PluginUpdateResult` field-for-field): the three flags carry mobile's
/// `false` defaults; `delta` is `{surface: [added...]}`. Derived view
/// recorded for the engine card: `capabilityDelta = delta_lines (non-empty)
/// ?: delta.map { "$it: ${added.joinToString() }" }`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PluginUpdateResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unchanged: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consent_required: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<std::collections::HashMap<String, Vec<String>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_lines: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `PUT api/dashboard/plugin-providers` body (mobile
/// `PluginProvidersPutRequest` field-for-field). The empty string SENTINEL
/// ("use config defaults") is carried verbatim — `Some("")` rides the wire
/// as `{"memory_provider": ""}`, never dropped to null.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PluginProvidersPutRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_engine: Option<String>,
}

/// `POST api/dashboard/plugins/{name}/visibility` body (mobile
/// `mapOf("hidden" to <bool>)` — a single-key map).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginVisibilityRequest {
    pub hidden: bool,
}

impl RestClient {
    /// `GET api/dashboard/plugins/hub` — the INSTALLED-plugins list (NOT a
    /// catalog; see the module doc).
    pub async fn get_plugins(&self) -> Result<PluginsHubResponse, RestError> {
        self.request_json(reqwest::Method::GET, "api/dashboard/plugins/hub", &[], None)
            .await
    }

    /// `GET api/dashboard/plugins/catalog`.
    pub async fn get_plugin_catalog(&self) -> Result<PluginCatalogResponse, RestError> {
        self.request_json(
            reqwest::Method::GET,
            "api/dashboard/plugins/catalog",
            &[],
            None,
        )
        .await
    }

    /// `POST api/dashboard/agent-plugins/install` (mobile `Response<Unit>`
    /// — any 2xx, body never parsed; the caller re-lists after).
    pub async fn install_plugin(&self, body: AgentPluginInstallBody) -> Result<(), RestError> {
        let value = serde_json::to_value(&body).map_err(|e| RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_unit(
            reqwest::Method::POST,
            "api/dashboard/agent-plugins/install",
            &[],
            Some(value),
        )
        .await
    }

    /// `POST api/dashboard/agent-plugins/{name}/update` — `accept_capabilities`
    /// is always encoded (mobile `PluginUpdateRequest`); the consent retry
    /// passes `true`, nothing changes until it (#1282).
    pub async fn update_plugin(
        &self,
        name: &str,
        accept_capabilities: bool,
    ) -> Result<PluginUpdateResult, RestError> {
        let body = serde_json::to_value(PluginUpdateRequest {
            accept_capabilities,
        })
        .map_err(|e| RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_json(
            reqwest::Method::POST,
            &format!("api/dashboard/agent-plugins/{name}/update"),
            &[],
            Some(body),
        )
        .await
    }

    /// `POST api/dashboard/agent-plugins/{name}/enable`.
    pub async fn enable_plugin(&self, name: &str) -> Result<(), RestError> {
        self.request_unit(
            reqwest::Method::POST,
            &format!("api/dashboard/agent-plugins/{name}/enable"),
            &[],
            None,
        )
        .await
    }

    /// `POST api/dashboard/agent-plugins/{name}/disable`.
    pub async fn disable_plugin(&self, name: &str) -> Result<(), RestError> {
        self.request_unit(
            reqwest::Method::POST,
            &format!("api/dashboard/agent-plugins/{name}/disable"),
            &[],
            None,
        )
        .await
    }

    /// `GET api/dashboard/plugins/rescan` (mobile `Response<Unit>`).
    pub async fn rescan_plugins(&self) -> Result<(), RestError> {
        self.request_unit(
            reqwest::Method::GET,
            "api/dashboard/plugins/rescan",
            &[],
            None,
        )
        .await
    }

    /// `POST api/dashboard/plugins/{name}/visibility` — body `{"hidden":
    /// <target>}` (mobile `togglePluginVisibility` map).
    pub async fn set_plugin_visibility(&self, name: &str, hidden: bool) -> Result<(), RestError> {
        let body = serde_json::to_value(PluginVisibilityRequest { hidden }).map_err(|e| {
            RestError::Decode {
                message: e.to_string(),
            }
        })?;
        self.request_unit(
            reqwest::Method::POST,
            &format!("api/dashboard/plugins/{name}/visibility"),
            &[],
            Some(body),
        )
        .await
    }

    /// `PUT api/dashboard/plugin-providers` (mobile `Response<Unit>`); the
    /// caller re-lists after success (mobile `loadPlugins(forceRefresh)).
    pub async fn save_plugin_providers(
        &self,
        body: PluginProvidersPutRequest,
    ) -> Result<(), RestError> {
        let value = serde_json::to_value(&body).map_err(|e| RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_unit(
            reqwest::Method::PUT,
            "api/dashboard/plugin-providers",
            &[],
            Some(value),
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_info_keeps_raw_fields_with_false_defaults() {
        let raw: PluginInfo = serde_json::from_value(serde_json::json!({
            "name": "kanban", "runtime_status": "enabled",
            "has_dashboard_manifest": true,
            "dashboard_manifest": {
                "label": "Kanban", "tab": {"path": "/kanban", "position": "left",
                                           "override": "kanban", "hidden": false},
                "has_api": true, "slots": ["kanban"]
            },
            "can_remove": true, "can_update_git": true,
            "auth_required": true, "auth_command": "hermes auth kanban",
            "user_hidden": false
        }))
        .unwrap();
        assert_eq!(raw.name, "kanban");
        assert_eq!(raw.runtime_status.as_deref(), Some("enabled"));
        // The mobile-boolean defaults decode as false when the key stays home.
        let bare: PluginInfo =
            serde_json::from_value(serde_json::json!({"name": "minimal"})).unwrap();
        assert_eq!(bare.has_dashboard_manifest, None);
        assert_eq!(bare.can_remove, None);
        assert_eq!(bare.runtime_status, None);
        // Rust-keyword member serializes by its wire name.
        let tab = raw
            .dashboard_manifest
            .as_ref()
            .and_then(|m| m.tab.as_ref())
            .unwrap();
        assert_eq!(tab.tab_override.as_deref(), Some("kanban"));
        let tjson = serde_json::to_value(tab).unwrap();
        assert!(tjson.get("override").is_some());
        assert!(tjson.get("tab_override").is_none());
    }

    #[test]
    fn plugins_hub_response_requires_plugins_row() {
        let r: PluginsHubResponse = serde_json::from_value(serde_json::json!({
            "plugins": [{"name": "kanban"}],
            "orphan_dashboard_plugins": [{"name": "ghost", "label": "Ghost"}],
            "providers": {"memory_provider": "sqlite",
                          "memory_options": [{"name": "sqlite"}],
                          "context_engine": "compressor"}
        }))
        .unwrap();
        assert_eq!(r.plugins.len(), 1);
        assert_eq!(
            r.orphan_dashboard_plugins[0].label.as_deref(),
            Some("Ghost")
        );
        let providers = r.providers.unwrap();
        assert_eq!(providers.memory_provider.as_deref(), Some("sqlite"));
        assert_eq!(providers.context_engine.as_deref(), Some("compressor"));
        assert_eq!(providers.memory_options[0].name, "sqlite");

        // plugins is required on mobile (no default) — absent = decode error.
        assert!(serde_json::from_value::<PluginsHubResponse>(serde_json::json!({})).is_err());
    }

    #[test]
    fn catalog_decodes_entries_removed_and_defaults() {
        let r: PluginCatalogResponse = serde_json::from_value(serde_json::json!({
            "entries": [{
                "name": "hermes-achievements", "catalog_name": "achievements",
                "repo": "https://github.com/…", "sha": "abc", "sha_short": "abc1234",
                "tier": "official", "requires_hermes": "0.4", "subdir": "plugins/a",
                "docs_url": "https://…", "platforms": ["linux", "macos"],
                "capabilities": {"provides_tools": [], "requires_env": ["KANBAN_DB"]},
                "capability_summary": "kanban board", "installed": true,
                "installed_sha": "abc", "update_available": true,
                "runtime_status": "disabled"
            }],
            "removed": [{"name": "legacy", "reason": "unmaintained", "date": "2026-09-01"}],
            "generated_at": "2026-10-15T09:00:00"
        }))
        .unwrap();
        let e = &r.entries[0];
        assert_eq!(e.catalog_name.as_deref(), Some("achievements"));
        assert_eq!(e.sha_short.as_deref(), Some("abc1234"));
        let caps = e.capabilities.as_ref().unwrap();
        assert_eq!(caps.requires_env, ["KANBAN_DB"]);
        assert_eq!(caps.provides_tools.len(), 0);
        assert_eq!(r.removed[0].reason.as_deref(), Some("unmaintained"));
        assert_eq!(r.generated_at.as_deref(), Some("2026-10-15T09:00:00"));

        let empty: PluginCatalogResponse = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(empty, PluginCatalogResponse::default());
    }

    #[test]
    fn install_body_omits_every_default_and_renames_ref() {
        // URL install toggles: only the keys that differ from the defaults ride.
        let url: serde_json::Value = serde_json::to_value(AgentPluginInstallBody {
            identifier: Some("https://github.com/org/plugin".into()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            url,
            serde_json::json!({"identifier": "https://github.com/org/plugin"})
        );

        // Catalog install: repo identifier + the catalog key; enable default
        // omitted (Server default true).
        let catalog: serde_json::Value = serde_json::to_value(AgentPluginInstallBody {
            identifier: Some("https://github.com/org/plugin".into()),
            catalog_name: Some("achievements".into()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            catalog,
            serde_json::json!({
                "identifier": "https://github.com/org/plugin",
                "catalog_name": "achievements"
            })
        );

        // A pinned ref install.
        let pinned: serde_json::Value = serde_json::to_value(AgentPluginInstallBody {
            identifier: Some("https://github.com/org/plugin".into()),
            reference: Some("v1.2.0".into()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            pinned,
            serde_json::json!({"identifier": "https://github.com/org/plugin", "ref": "v1.2.0"})
        );
    }

    #[test]
    fn plugin_update_flows_both_attempts() {
        // First attempt: HTTP success is not update success — consent gates.
        let consent: PluginUpdateResult = serde_json::from_value(serde_json::json!({
            "ok": false, "consent_required": true,
            "delta": {"tools": ["kanban.board"]},
            "delta_lines": ["tools: +kanban.board"]
        }))
        .unwrap();
        assert_eq!(consent.consent_required, Some(true));
        assert_eq!(consent.delta.as_ref().unwrap()["tools"], ["kanban.board"]);
        assert_eq!(
            consent.delta_lines.as_deref(),
            Some(["tools: +kanban.board".to_owned()].as_slice())
        );

        // Confirmed retry: ok/unchanged.
        let done: PluginUpdateResult = serde_json::from_value(serde_json::json!({
            "ok": true, "unchanged": false, "sha": "new"
        }))
        .unwrap();
        assert_eq!(done.ok, Some(true));
        assert_eq!(done.unchanged, Some(false));
        // tolerates unknown extra keys silently (decode-side)
        let extra: PluginUpdateResult = serde_json::from_value(serde_json::json!({
            "ok": true, "future_field": {"x": 1}
        }))
        .unwrap();
        assert_eq!(extra.ok, Some(true));

        let request = serde_json::to_value(PluginUpdateRequest {
            accept_capabilities: true,
        })
        .unwrap();
        assert_eq!(request, serde_json::json!({"accept_capabilities": true}));
    }

    #[test]
    fn provider_save_carries_the_builtin_empty_string_sentinel() {
        // Builtin selection is an EMPTY STRING on the wire, never an omission.
        let builtin: serde_json::Value = serde_json::to_value(PluginProvidersPutRequest {
            memory_provider: Some(String::new()),
            context_engine: Some("compressor".into()),
        })
        .unwrap();
        assert_eq!(
            builtin,
            serde_json::json!({"memory_provider": "", "context_engine": "compressor"})
        );

        let unset: serde_json::Value = serde_json::to_value(PluginProvidersPutRequest {
            memory_provider: Some("sqlite".into()),
            context_engine: None,
        })
        .unwrap();
        assert_eq!(unset, serde_json::json!({"memory_provider": "sqlite"}));
    }
}
