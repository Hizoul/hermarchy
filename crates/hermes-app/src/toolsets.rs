//! E3.7 Toolsets section engine — one tokio task, one inbox channel, PURE
//! REST (no change-push events exist for toolsets — protocol-notes E3.2).
//!
//! Port of the mobile toolsets screens: `ToolsetsViewModel.kt` (list +
//! optimistic toggle), `ToolsetDetailViewModel.kt` (config load, provider
//! select, env save/clear/reveal, post-setup spawn + 1.2 s action-status
//! poll). The trace and every desktop delta live in docs/protocol-notes.md
//! §"Toolsets section (E3.7)".
//!
//! Split mirrors config.rs/logs.rs: ALL logic lives here (Qt-free). The
//! QObject in `crate::toolsets_bridge` only binds snapshots to Qt properties
//! and forwards GUI commands. Secrets (env values, revealed values) ride the
//! snapshot to the UI only — nothing in this file logs them.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use hermes_proto::rest::{
    ActionStatusResponse, AuthMode, EnvVarDeleteRequest, EnvVarRevealRequest, RestClient,
    ServerEndpoint, Toolset, ToolsetConfigResponse, ToolsetEnvUpdateRequest,
    ToolsetEnvUpdateResponse, ToolsetPostSetupRequest, ToolsetPostSetupResponse, ToolsetProvider,
    ToolsetProviderSelectRequest, ToolsetProviderSelectResponse, ToolsetToggleRequest,
};
use hermes_store::{ProfileAuthMode, ProfileStore};
use serde::Serialize;
use tokio::runtime::Runtime;
use tokio::sync::mpsc as tio_mpsc;
use tokio::task::AbortHandle;

use crate::connect::AUTH_STALE_MESSAGE;

// ── Pure core — no Qt, no tokio, unit-tested here ────────────────────────────

/// Mobile `ToolsetDetailViewModel.kt:~296` — `delay(1200)` between polls.
pub const POST_SETUP_POLL_INTERVAL: Duration = Duration::from_millis(1200);

/// Mobile fallback when the spawn answer omits `name`.
pub const POST_SETUP_DEFAULT_ACTION: &str = "tools-post-setup";

/// The list's status filter (mobile `StatusFilter`, SharedComponents.kt).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusFilter {
    #[default]
    All,
    Enabled,
    Disabled,
}

impl StatusFilter {
    pub fn key(self) -> &'static str {
        match self {
            StatusFilter::All => "all",
            StatusFilter::Enabled => "enabled",
            StatusFilter::Disabled => "disabled",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "all" => Some(StatusFilter::All),
            "enabled" => Some(StatusFilter::Enabled),
            "disabled" => Some(StatusFilter::Disabled),
            _ => None,
        }
    }

    pub fn matches(self, enabled: bool) -> bool {
        match self {
            StatusFilter::All => true,
            StatusFilter::Enabled => enabled,
            StatusFilter::Disabled => !enabled,
        }
    }
}

/// Mobile row title: `label ?: name.replaceFirstChar(uppercase)`.
pub fn toolset_title(toolset: &Toolset) -> String {
    match &toolset.label {
        Some(label) => label.clone(),
        None => {
            let mut chars = toolset.name.chars();
            match chars.next() {
                Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        }
    }
}

/// Mobile `ToolsetsScreen.kt:72-80`: status filter AND a case-insensitive
/// contains over name / label / description (empty query matches all).
/// Server order is preserved.
pub fn filter_toolsets(toolsets: &[Toolset], query: &str, filter: StatusFilter) -> Vec<Toolset> {
    let q = query.to_lowercase();
    toolsets
        .iter()
        .filter(|t| {
            filter.matches(t.enabled)
                && (t.name.to_lowercase().contains(&q)
                    || t.label
                        .as_deref()
                        .is_some_and(|l| l.to_lowercase().contains(&q))
                    || t.description
                        .as_deref()
                        .is_some_and(|d| d.to_lowercase().contains(&q)))
        })
        .cloned()
        .collect()
}

/// Readiness cue kind — the badge colour family (`StatusBadgeType` on mobile).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusKind {
    Success,
    Warning,
}

impl StatusKind {
    pub fn key(self) -> &'static str {
        match self {
            StatusKind::Success => "success",
            StatusKind::Warning => "warning",
        }
    }
}

/// Mobile `statusTextRes` + `statusType` (ToolsetDetailScreen.kt:681-730),
/// strings from `values/strings.xml:968-971`. Unknown or absent `status`
/// falls back to the legacy env-var heuristic (ready iff no env vars or all
/// set) — older backends omit `status`.
pub fn provider_readiness(provider: &ToolsetProvider) -> (&'static str, StatusKind) {
    match provider.status.as_deref() {
        Some("ready") => ("Ready", StatusKind::Success),
        Some("needs_keys") => ("Needs keys", StatusKind::Warning),
        Some("needs_auth") => ("Needs sign-in", StatusKind::Warning),
        Some("needs_setup") => ("Needs setup", StatusKind::Warning),
        _ => {
            if provider.env_vars.is_empty() || provider.env_vars.iter().all(|v| v.is_set) {
                ("Ready", StatusKind::Success)
            } else {
                ("Needs keys", StatusKind::Warning)
            }
        }
    }
}

/// Mobile `saveEnvVar` guard (`ToolsetDetailViewModel.kt:172`): a blank
/// value never produces a request — "leave unchanged" is the default, so
/// nothing is sent. One pair per call (mobile parity).
pub fn env_save_request(key: &str, value: &str) -> Option<ToolsetEnvUpdateRequest> {
    if value.trim().is_empty() {
        return None;
    }
    Some(ToolsetEnvUpdateRequest {
        env: BTreeMap::from([(key.to_owned(), value.to_owned())]),
        profile: None,
    })
}

/// Post-setup terminal rule (mobile `done = data.running != true`): the
/// poll stops and the config reloads once the action is no longer running.
/// An absent `running` counts as done.
pub fn is_post_setup_terminal(status: &ActionStatusResponse) -> bool {
    status.running != Some(true)
}

/// Mobile select toast (`ToolsetDetailViewModel.kt:139-144`).
pub fn select_provider_toast(provider: &str, resp: &ToolsetProviderSelectResponse) -> String {
    if resp.needs_nous_auth {
        format!("Backend set to {provider} — needs Nous Portal sign-in to activate")
    } else {
        format!("Backend set to {provider}")
    }
}

/// Mobile post-setup exit line (`strings.xml:992-993`).
pub fn post_setup_done_text(code: i64) -> String {
    if code == 0 {
        format!("Setup finished (exit {code})")
    } else {
        format!("Setup failed (exit {code})")
    }
}

/// Mobile `patchEnvIsSet`: flip one env row's `is_set` across providers.
pub fn patch_env_is_set(config: &mut ToolsetConfigResponse, key: &str, is_set: bool) {
    for provider in &mut config.providers {
        for var in &mut provider.env_vars {
            if var.key == key {
                var.is_set = is_set;
            }
        }
    }
}

// ── Rendered views + snapshot ───────────────────────────────────────────────

/// One list row (serialized to JSON for the QML list delegate).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolsetRowView {
    pub name: String,
    pub title: String,
    pub description: Option<String>,
    pub enabled: bool,
    pub available: Option<bool>,
    pub configured: Option<bool>,
    pub tools: Vec<String>,
}

/// One env-var row inside a provider card.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EnvVarView {
    pub key: String,
    pub prompt: Option<String>,
    pub url: Option<String>,
    pub is_set: bool,
    /// Present only while the value is revealed (secret — UI only).
    pub revealed: Option<String>,
    pub saving: bool,
    pub deleting: bool,
}

/// One provider card (the detail page's rows).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProviderView {
    pub name: String,
    pub badge: Option<String>,
    pub tag: Option<String>,
    pub status_text: String,
    pub status_kind: String,
    pub is_active: bool,
    pub requires_nous_auth: bool,
    pub expanded: bool,
    pub selecting: bool,
    pub env_vars: Vec<EnvVarView>,
    /// `status == "ready"` — mobile's `installed` flag for the runner.
    pub installed: bool,
    pub post_setup: Option<String>,
    /// Runner state for THIS provider's post-setup key (empty when idle).
    pub runner_running: bool,
    pub runner_lines: Vec<String>,
    pub runner_done_text: String,
}

/// Everything the Toolsets bridge renders.
#[derive(Debug, Clone, Default)]
pub struct ToolsetsSnapshot {
    pub list_rows: Vec<ToolsetRowView>,
    pub search_query: String,
    pub status_filter: String,
    pub list_loading: bool,
    pub list_error: String,
    /// "" = the list page; a toolset name = the detail page is open.
    pub detail_name: String,
    pub detail_title: String,
    pub detail_loading: bool,
    pub detail_error: String,
    pub active_search_backend: String,
    pub active_extract_backend: String,
    pub providers: Vec<ProviderView>,
    /// The `has_category` answer (false ⇒ "no configurable backends").
    pub has_category: bool,
    pub pending_delete_key: String,
    pub toast: String,
    pub error_auth_stale: bool,
    /// Completed GET fetches (list or config) — the smoke's load proof.
    pub refresh_seq: u64,
    /// Fixture-mode only: the most recent write call + its JSON body
    /// (smoke path/method/body assertions; never a live secret — the body
    /// of an env save carries the value, so fixture bodies are fake keys).
    pub last_write_call: String,
    pub last_write_body: String,
}

// ── Engine ops (bridge → engine) ────────────────────────────────────────────

#[derive(Debug)]
pub enum ToolsetsOp {
    /// Attach to a saved connection profile (empty id = the SELECTED one).
    Activate {
        profile_id: String,
    },
    /// Fresh list load (activation / explicit retry / after an action).
    Refresh,
    SetSearchQuery {
        query: String,
    },
    SetStatusFilter {
        filter: String,
    },
    /// Optimistic toggle; the server answer decides the final state.
    Toggle {
        name: String,
    },
    /// Drill into one toolset (drops every prior detail state first).
    OpenDetail {
        name: String,
    },
    CloseDetail,
    RefreshDetail,
    ToggleProviderExpanded {
        provider: String,
    },
    SelectProvider {
        provider: String,
    },
    SaveEnv {
        key: String,
        value: String,
    },
    /// Destructive gate: opens the confirm state; nothing is sent yet.
    RequestDeleteEnv {
        key: String,
    },
    CancelDeleteEnv,
    ConfirmDeleteEnv,
    RevealEnv {
        key: String,
    },
    HideEnv {
        key: String,
    },
    RunPostSetup {
        key: String,
    },
    ClosePostSetup,
    /// Internal: one action-status answer from the poll task.
    PostSetupTick {
        toolset: String,
        status: ActionStatusResponse,
    },
    /// --settingssmoke only: canned in-memory fixture, no sockets.
    StartFixture,
}

#[derive(Default)]
pub struct ToolsetsEngineConfig {
    pub profiles_dir: Option<std::path::PathBuf>,
}

/// GUI-thread handle: ops enqueue, snapshots pump.
pub struct ToolsetsEngine {
    rx: Arc<Mutex<mpsc::Receiver<ToolsetsSnapshot>>>,
    ops: tio_mpsc::UnboundedSender<ToolsetsOp>,
    _rt: Runtime,
}

impl ToolsetsEngine {
    pub fn with_config(cfg: ToolsetsEngineConfig) -> Self {
        let (snapshot_tx, rx) = mpsc::channel();
        let (ops_tx, ops_rx) = tio_mpsc::unbounded_channel();
        let rt = Runtime::new().expect("tokio runtime for the toolsets engine");
        // Hermetic --selftest: no engine task (config/logs parity).
        if !std::env::args().any(|arg| arg == "--selftest") {
            let task = EngineTask {
                cfg,
                inbox: ops_rx,
                ops_tx: ops_tx.clone(),
                snapshot_tx,
                api: None,
                wired_profile_id: None,
                profiles: None,
                toolsets: Vec::new(),
                list_loading: false,
                list_error: String::new(),
                search_query: String::new(),
                status_filter: StatusFilter::All,
                detail_name: String::new(),
                detail: None,
                detail_loading: false,
                detail_error: String::new(),
                expanded: String::new(),
                selecting: String::new(),
                saving_env: String::new(),
                deleting_env: String::new(),
                pending_delete: String::new(),
                revealed: BTreeMap::new(),
                post_setup: None,
                poll: None,
                toast: String::new(),
                error_auth_stale: false,
                refresh_seq: 0,
                dirty: true,
            };
            rt.spawn(task.run());
        }
        ToolsetsEngine {
            rx: Arc::new(Mutex::new(rx)),
            ops: ops_tx,
            _rt: rt,
        }
    }

    pub fn receiver(&self) -> Arc<Mutex<mpsc::Receiver<ToolsetsSnapshot>>> {
        self.rx.clone()
    }

    fn send(&self, op: ToolsetsOp) {
        let _ = self.ops.send(op);
    }

    pub fn activate(&self, profile_id: &str) {
        self.send(ToolsetsOp::Activate {
            profile_id: profile_id.to_owned(),
        });
    }

    pub fn refresh(&self) {
        self.send(ToolsetsOp::Refresh);
    }

    pub fn set_search_query(&self, query: &str) {
        self.send(ToolsetsOp::SetSearchQuery {
            query: query.to_owned(),
        });
    }

    pub fn set_status_filter(&self, filter: &str) {
        self.send(ToolsetsOp::SetStatusFilter {
            filter: filter.to_owned(),
        });
    }

    pub fn toggle(&self, name: &str) {
        self.send(ToolsetsOp::Toggle {
            name: name.to_owned(),
        });
    }

    pub fn open_detail(&self, name: &str) {
        self.send(ToolsetsOp::OpenDetail {
            name: name.to_owned(),
        });
    }

    pub fn close_detail(&self) {
        self.send(ToolsetsOp::CloseDetail);
    }

    pub fn refresh_detail(&self) {
        self.send(ToolsetsOp::RefreshDetail);
    }

    pub fn toggle_provider_expanded(&self, provider: &str) {
        self.send(ToolsetsOp::ToggleProviderExpanded {
            provider: provider.to_owned(),
        });
    }

    pub fn select_provider(&self, provider: &str) {
        self.send(ToolsetsOp::SelectProvider {
            provider: provider.to_owned(),
        });
    }

    pub fn save_env(&self, key: &str, value: &str) {
        self.send(ToolsetsOp::SaveEnv {
            key: key.to_owned(),
            value: value.to_owned(),
        });
    }

    pub fn request_delete_env(&self, key: &str) {
        self.send(ToolsetsOp::RequestDeleteEnv {
            key: key.to_owned(),
        });
    }

    pub fn cancel_delete_env(&self) {
        self.send(ToolsetsOp::CancelDeleteEnv);
    }

    pub fn confirm_delete_env(&self) {
        self.send(ToolsetsOp::ConfirmDeleteEnv);
    }

    pub fn reveal_env(&self, key: &str) {
        self.send(ToolsetsOp::RevealEnv {
            key: key.to_owned(),
        });
    }

    pub fn hide_env(&self, key: &str) {
        self.send(ToolsetsOp::HideEnv {
            key: key.to_owned(),
        });
    }

    pub fn run_post_setup(&self, key: &str) {
        self.send(ToolsetsOp::RunPostSetup {
            key: key.to_owned(),
        });
    }

    pub fn close_post_setup(&self) {
        self.send(ToolsetsOp::ClosePostSetup);
    }

    pub fn start_fixture(&self) {
        self.send(ToolsetsOp::StartFixture);
    }
}

// ── The REST surface, live or canned ────────────────────────────────────────

/// The two transports behind one set of typed calls. `Live` = the
/// per-profile RestClient; `Fixture` = in-memory canned state for the
/// --settingssmoke leg (no sockets, no stores).
#[derive(Clone)]
enum Api {
    Live(Arc<RestClient>),
    Fixture(Arc<Mutex<FixtureState>>),
}

impl Api {
    async fn get_toolsets(&self) -> Result<Vec<Toolset>, String> {
        match self {
            Api::Live(rest) => rest.get_toolsets().await.map_err(|e| e.to_string()),
            Api::Fixture(f) => Ok(f.lock().expect("fixture").toolsets.clone()),
        }
    }

    /// `PUT api/tools/toolsets/{name}` body `{enabled}`.
    async fn toggle(&self, name: &str, enabled: bool) -> Result<(), String> {
        let req = ToolsetToggleRequest {
            enabled,
            profile: None,
        };
        match self {
            Api::Live(rest) => rest
                .toggle_toolset(name, &req)
                .await
                .map_err(|e| e.to_string()),
            Api::Fixture(f) => {
                let mut g = f.lock().expect("fixture");
                g.record_write(format!("PUT api/tools/toolsets/{name}"), &req);
                if let Some(t) = g.toolsets.iter_mut().find(|t| t.name == name) {
                    t.enabled = enabled;
                }
                Ok(())
            }
        }
    }

    async fn get_config(&self, name: &str) -> Result<ToolsetConfigResponse, String> {
        match self {
            Api::Live(rest) => rest
                .get_toolset_config(name)
                .await
                .map_err(|e| e.to_string()),
            Api::Fixture(f) => f
                .lock()
                .expect("fixture")
                .configs
                .get(name)
                .cloned()
                .ok_or_else(|| format!("no fixture config for {name}")),
        }
    }

    /// `PUT api/tools/toolsets/{name}/provider` body `{provider}`.
    async fn select(
        &self,
        name: &str,
        provider: &str,
    ) -> Result<ToolsetProviderSelectResponse, String> {
        let req = ToolsetProviderSelectRequest {
            provider: provider.to_owned(),
            profile: None,
        };
        match self {
            Api::Live(rest) => rest
                .select_toolset_provider(name, &req)
                .await
                .map_err(|e| e.to_string()),
            Api::Fixture(f) => {
                let mut g = f.lock().expect("fixture");
                g.record_write(format!("PUT api/tools/toolsets/{name}/provider"), &req);
                let cfg = g
                    .configs
                    .get_mut(name)
                    .ok_or_else(|| format!("no fixture config for {name}"))?;
                cfg.active_provider = Some(provider.to_owned());
                let needs_nous_auth = cfg
                    .providers
                    .iter()
                    .find(|p| p.name == provider)
                    .is_some_and(|p| p.requires_nous_auth);
                for p in &mut cfg.providers {
                    p.is_active = p.name == provider;
                }
                Ok(ToolsetProviderSelectResponse {
                    ok: true,
                    name: Some(name.to_owned()),
                    provider: Some(provider.to_owned()),
                    needs_nous_auth,
                    feature: None,
                })
            }
        }
    }

    /// `PUT api/tools/toolsets/{name}/env` body `{env: {KEY: value}}`.
    async fn save_env(
        &self,
        name: &str,
        req: &ToolsetEnvUpdateRequest,
    ) -> Result<ToolsetEnvUpdateResponse, String> {
        match self {
            Api::Live(rest) => rest
                .save_toolset_env(name, req)
                .await
                .map_err(|e| e.to_string()),
            Api::Fixture(f) => {
                let mut g = f.lock().expect("fixture");
                g.record_write(format!("PUT api/tools/toolsets/{name}/env"), req);
                let (key, value) = req
                    .env
                    .iter()
                    .next()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .ok_or_else(|| "empty env body".to_owned())?;
                // Fixture allowlist: only keys declared by the config.
                let declared = g.configs.get(name).is_some_and(|c| {
                    c.providers
                        .iter()
                        .any(|p| p.env_vars.iter().any(|v| v.key == key))
                });
                if !declared {
                    return Ok(ToolsetEnvUpdateResponse {
                        ok: true,
                        name: Some(name.to_owned()),
                        saved: Vec::new(),
                        skipped: vec![key],
                        is_set: BTreeMap::new(),
                    });
                }
                g.env.insert(key.clone(), value);
                if let Some(cfg) = g.configs.get_mut(name) {
                    patch_env_is_set(cfg, &key, true);
                }
                Ok(ToolsetEnvUpdateResponse {
                    ok: true,
                    name: Some(name.to_owned()),
                    saved: vec![key.clone()],
                    skipped: Vec::new(),
                    is_set: BTreeMap::from([(key, true)]),
                })
            }
        }
    }

    /// `DELETE api/env` body `{key}` (E3.1 shared method).
    async fn delete_env(&self, key: &str) -> Result<(), String> {
        let req = EnvVarDeleteRequest {
            key: key.to_owned(),
            profile: None,
        };
        match self {
            Api::Live(rest) => rest.delete_env_var(req).await.map_err(|e| e.to_string()),
            Api::Fixture(f) => {
                let mut g = f.lock().expect("fixture");
                g.record_write("DELETE api/env".to_owned(), &req);
                g.env.remove(key);
                for cfg in g.configs.values_mut() {
                    patch_env_is_set(cfg, key, false);
                }
                Ok(())
            }
        }
    }

    /// `POST api/env/reveal` body `{key}` (E3.1 shared method). The value
    /// is a secret: returned to the caller only, never logged.
    async fn reveal_env(&self, key: &str) -> Result<String, String> {
        let req = EnvVarRevealRequest {
            key: key.to_owned(),
            profile: None,
        };
        match self {
            Api::Live(rest) => rest
                .reveal_env_var(req)
                .await
                .map(|r| r.value)
                .map_err(|e| e.to_string()),
            Api::Fixture(f) => f
                .lock()
                .expect("fixture")
                .env
                .get(key)
                .cloned()
                .ok_or_else(|| format!("{key} is not set")),
        }
    }

    /// `POST api/tools/toolsets/{name}/post-setup` body `{key}`.
    async fn post_setup(&self, name: &str, key: &str) -> Result<ToolsetPostSetupResponse, String> {
        let req = ToolsetPostSetupRequest {
            key: key.to_owned(),
            profile: None,
        };
        match self {
            Api::Live(rest) => rest
                .run_toolset_post_setup(name, &req)
                .await
                .map_err(|e| e.to_string()),
            Api::Fixture(f) => {
                let mut g = f.lock().expect("fixture");
                g.record_write(format!("POST api/tools/toolsets/{name}/post-setup"), &req);
                g.post_setup_polls = 0;
                Ok(ToolsetPostSetupResponse {
                    ok: true,
                    pid: Some(4242),
                    name: Some(POST_SETUP_DEFAULT_ACTION.to_owned()),
                    key: Some(key.to_owned()),
                })
            }
        }
    }

    /// `GET api/actions/{name}/status` (E3.1 `get_action_status`, default
    /// `lines=200`).
    async fn action_status(&self, action: &str) -> Result<ActionStatusResponse, String> {
        match self {
            Api::Live(rest) => rest
                .get_action_status(action, None)
                .await
                .map_err(|e| e.to_string()),
            Api::Fixture(f) => {
                let mut g = f.lock().expect("fixture");
                g.post_setup_polls += 1;
                if g.post_setup_polls == 1 {
                    return Ok(ActionStatusResponse {
                        exit_code: None,
                        lines: Some(vec!["Installing ddgs…".to_owned()]),
                        name: Some(action.to_owned()),
                        pid: Some(4242),
                        running: Some(true),
                    });
                }
                if let Some(cfg) = g.configs.get_mut("web") {
                    for p in &mut cfg.providers {
                        if p.name == "duckduckgo" {
                            p.status = Some("ready".to_owned());
                        }
                    }
                }
                Ok(ActionStatusResponse {
                    exit_code: Some(0),
                    lines: Some(vec!["Installing ddgs…".to_owned(), "ddgs ready".to_owned()]),
                    name: Some(action.to_owned()),
                    pid: Some(4242),
                    running: Some(false),
                })
            }
        }
    }
}

/// Canned fixture state (--settingssmoke). `last_write_*` mirror the
/// config fixture's path+method+body proof.
#[derive(Default)]
pub struct FixtureState {
    toolsets: Vec<Toolset>,
    configs: BTreeMap<String, ToolsetConfigResponse>,
    env: BTreeMap<String, String>,
    post_setup_polls: u32,
    last_write_call: String,
    last_write_body: String,
}

impl FixtureState {
    fn record_write<B: Serialize>(&mut self, call: String, body: &B) {
        self.last_write_call = call;
        self.last_write_body = serde_json::to_string(body).unwrap_or_default();
    }
}

fn fixture_state() -> FixtureState {
    let toolsets: Vec<Toolset> = serde_json::from_value(serde_json::json!([
        {"name": "web", "label": "Web", "description": "Search and extract web pages",
         "enabled": true, "available": true, "configured": false,
         "tools": ["web_search", "web_extract"]},
        {"name": "browser", "label": "Browser", "description": "Drive a headless browser",
         "enabled": false, "available": true, "configured": false,
         "tools": ["browser_navigate"]},
        {"name": "terminal", "enabled": true, "available": true, "configured": true,
         "tools": ["terminal"]}
    ]))
    .expect("fixture toolsets decode");
    let web: ToolsetConfigResponse = serde_json::from_value(serde_json::json!({
        "name": "web",
        "has_category": true,
        "providers": [
            {"name": "exa", "badge": "Free tier", "tag": "Neural search",
             "env_vars": [{"key": "EXA_API_KEY", "prompt": "Exa API key",
                           "url": "https://exa.ai", "is_set": false}],
             "requires_nous_auth": false, "is_active": true, "status": "needs_keys"},
            {"name": "firecrawl", "tag": "Managed",
             "env_vars": [{"key": "FIRECRAWL_API_KEY", "is_set": true}],
             "requires_nous_auth": true, "is_active": false, "status": "needs_auth"},
            {"name": "duckduckgo", "tag": "No key", "env_vars": [],
             "post_setup": "ddgs", "is_active": false, "status": "needs_setup"}
        ],
        "active_provider": "exa",
        "active_search_backend": "exa",
        "active_extract_backend": "firecrawl"
    }))
    .expect("fixture web config decodes");
    let browser: ToolsetConfigResponse = serde_json::from_value(serde_json::json!({
        "name": "browser", "has_category": false, "providers": []
    }))
    .expect("fixture browser config decodes");
    let mut configs = BTreeMap::new();
    configs.insert("web".to_owned(), web);
    configs.insert("browser".to_owned(), browser);
    let env = BTreeMap::from([("FIRECRAWL_API_KEY".to_owned(), "fc-fixture-key".to_owned())]);
    FixtureState {
        toolsets,
        configs,
        env,
        ..FixtureState::default()
    }
}

/// Canned toolset list (exposed for the Rust smoke table).
pub fn fixture_toolsets() -> Vec<Toolset> {
    fixture_state().toolsets
}

fn provider_view(
    provider: &ToolsetProvider,
    expanded: &str,
    selecting: &str,
    saving_env: &str,
    deleting_env: &str,
    revealed: &BTreeMap<String, String>,
    run: Option<&PostSetupRun>,
) -> ProviderView {
    let (status_text, status_kind) = provider_readiness(provider);
    let runner = run.filter(|r| provider.post_setup.as_deref() == Some(r.key.as_str()));
    ProviderView {
        name: provider.name.clone(),
        badge: provider.badge.clone(),
        tag: provider.tag.clone(),
        status_text: status_text.to_owned(),
        status_kind: status_kind.key().to_owned(),
        is_active: provider.is_active,
        requires_nous_auth: provider.requires_nous_auth,
        expanded: expanded == provider.name,
        selecting: selecting == provider.name,
        env_vars: provider
            .env_vars
            .iter()
            .map(|v| EnvVarView {
                key: v.key.clone(),
                prompt: v.prompt.clone(),
                url: v.url.clone(),
                is_set: v.is_set,
                revealed: revealed.get(&v.key).cloned(),
                saving: saving_env == v.key,
                deleting: deleting_env == v.key,
            })
            .collect(),
        installed: provider.status.as_deref() == Some("ready"),
        post_setup: provider.post_setup.clone(),
        runner_running: runner.is_some_and(|r| r.running),
        runner_lines: runner.map(|r| r.lines.clone()).unwrap_or_default(),
        runner_done_text: runner
            .and_then(|r| r.exit_code)
            .map(post_setup_done_text)
            .unwrap_or_default(),
    }
}

// ── The engine task ─────────────────────────────────────────────────────────

/// One post-setup run's live state (mobile `PostSetupState`).
#[derive(Debug, Clone)]
struct PostSetupRun {
    key: String,
    running: bool,
    lines: Vec<String>,
    exit_code: Option<i64>,
}

/// Poll the action status until it is terminal (mobile loop, :296-310):
/// delay first, then GET; a failed GET is skipped silently (mobile parity).
/// Every good answer is forwarded to the engine inbox.
async fn poll_post_setup(
    api: Api,
    action: String,
    toolset: String,
    tx: tio_mpsc::UnboundedSender<ToolsetsOp>,
) {
    loop {
        tokio::time::sleep(POST_SETUP_POLL_INTERVAL).await;
        let Ok(status) = api.action_status(&action).await else {
            continue;
        };
        let terminal = is_post_setup_terminal(&status);
        if tx
            .send(ToolsetsOp::PostSetupTick {
                toolset: toolset.clone(),
                status,
            })
            .is_err()
            || terminal
        {
            return;
        }
    }
}

/// Attach to a saved connection profile — the logs/config activation shape
/// (secrets via the profile store; never through QML).
async fn connect_profile(
    cfg: &ToolsetsEngineConfig,
    profiles: &mut Option<ProfileStore>,
    profile_id: &str,
) -> Result<(RestClient, String), (String, bool)> {
    if profiles.is_none() {
        let opened = match &cfg.profiles_dir {
            Some(dir) => ProfileStore::open(dir),
            None => ProfileStore::open_default(),
        };
        match opened {
            Ok(store) => *profiles = Some(store),
            Err(e) => return Err((format!("profile store unavailable: {e}"), false)),
        }
    }
    let store = profiles.as_ref().expect("profiles opened");
    let snapshot = store.snapshot();
    let profile = if profile_id.is_empty() {
        snapshot.selected().cloned()
    } else {
        snapshot.by_id(profile_id).cloned()
    };
    let Some(profile) = profile else {
        return Err((
            "No saved connection profile — connect on the Connect screen.".into(),
            false,
        ));
    };
    let secrets = store.secrets_for(&profile.id);
    let endpoint = ServerEndpoint::parse(&profile.base_url).unwrap_or_else(|_| {
        ServerEndpoint::parse("http://127.0.0.1:1").expect("fallback endpoint")
    });
    let client = match profile.auth_mode {
        ProfileAuthMode::Ticket => {
            let Some(cookie) = secrets.session_cookie.filter(|c| !c.trim().is_empty()) else {
                return Err((
                    "gated profile has no session cookie — sign in again".into(),
                    true,
                ));
            };
            let rest = RestClient::builder(endpoint)
                .auth_mode(AuthMode::Basic {
                    username: String::new(),
                    password: String::new(),
                })
                .build()
                .map_err(|e| (format!("rest client unavailable: {e}"), false))?;
            rest.set_session_cookie(Some(cookie.as_str()));
            rest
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
                return Err((AUTH_STALE_MESSAGE.to_owned(), true));
            }
            RestClient::builder(endpoint)
                .auth_mode(AuthMode::Token { token })
                .build()
                .map_err(|e| (format!("rest client unavailable: {e}"), false))?
        }
    };
    Ok((client, profile.id))
}

/// The engine task; mutates loop-owned state serially through the inbox.
struct EngineTask {
    cfg: ToolsetsEngineConfig,
    inbox: tio_mpsc::UnboundedReceiver<ToolsetsOp>,
    /// Clone of the inbox sender — the poll task ticks back through it.
    ops_tx: tio_mpsc::UnboundedSender<ToolsetsOp>,
    snapshot_tx: mpsc::Sender<ToolsetsSnapshot>,
    api: Option<Api>,
    wired_profile_id: Option<String>,
    profiles: Option<ProfileStore>,
    toolsets: Vec<Toolset>,
    list_loading: bool,
    list_error: String,
    search_query: String,
    status_filter: StatusFilter,
    detail_name: String,
    detail: Option<ToolsetConfigResponse>,
    detail_loading: bool,
    detail_error: String,
    expanded: String,
    selecting: String,
    saving_env: String,
    deleting_env: String,
    pending_delete: String,
    revealed: BTreeMap<String, String>,
    post_setup: Option<PostSetupRun>,
    poll: Option<AbortHandle>,
    toast: String,
    error_auth_stale: bool,
    refresh_seq: u64,
    dirty: bool,
}

impl EngineTask {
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

    fn snapshot(&self) -> ToolsetsSnapshot {
        let (last_write_call, last_write_body) = match &self.api {
            Some(Api::Fixture(f)) => {
                let g = f.lock().expect("fixture");
                (g.last_write_call.clone(), g.last_write_body.clone())
            }
            _ => (String::new(), String::new()),
        };
        let providers = self
            .detail
            .as_ref()
            .map(|cfg| {
                cfg.providers
                    .iter()
                    .map(|p| {
                        provider_view(
                            p,
                            &self.expanded,
                            &self.selecting,
                            &self.saving_env,
                            &self.deleting_env,
                            &self.revealed,
                            self.post_setup.as_ref(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        ToolsetsSnapshot {
            list_rows: filter_toolsets(&self.toolsets, &self.search_query, self.status_filter)
                .iter()
                .map(|t| ToolsetRowView {
                    name: t.name.clone(),
                    title: toolset_title(t),
                    description: t.description.clone(),
                    enabled: t.enabled,
                    available: t.available,
                    configured: t.configured,
                    tools: t.tools.clone().unwrap_or_default(),
                })
                .collect(),
            search_query: self.search_query.clone(),
            status_filter: self.status_filter.key().to_owned(),
            list_loading: self.list_loading,
            list_error: self.list_error.clone(),
            detail_name: self.detail_name.clone(),
            detail_title: self
                .toolsets
                .iter()
                .find(|t| t.name == self.detail_name)
                .map(toolset_title)
                .unwrap_or_else(|| self.detail_name.clone()),
            detail_loading: self.detail_loading,
            detail_error: self.detail_error.clone(),
            active_search_backend: self
                .detail
                .as_ref()
                .and_then(|c| c.active_search_backend.clone())
                .unwrap_or_default(),
            active_extract_backend: self
                .detail
                .as_ref()
                .and_then(|c| c.active_extract_backend.clone())
                .unwrap_or_default(),
            providers,
            has_category: self.detail.as_ref().is_some_and(|c| c.has_category),
            pending_delete_key: self.pending_delete.clone(),
            toast: self.toast.clone(),
            error_auth_stale: self.error_auth_stale,
            refresh_seq: self.refresh_seq,
            last_write_call,
            last_write_body,
        }
    }

    async fn handle_op(&mut self, op: ToolsetsOp) {
        match op {
            ToolsetsOp::Activate { profile_id } => self.op_activate(profile_id).await,
            ToolsetsOp::Refresh => self.load_list().await,
            ToolsetsOp::SetSearchQuery { query } => {
                self.search_query = query;
                self.mark_dirty();
            }
            ToolsetsOp::SetStatusFilter { filter } => {
                if let Some(parsed) = StatusFilter::from_key(&filter) {
                    self.status_filter = parsed;
                    self.mark_dirty();
                }
            }
            ToolsetsOp::Toggle { name } => self.op_toggle(name).await,
            ToolsetsOp::OpenDetail { name } => self.op_open_detail(name).await,
            ToolsetsOp::CloseDetail => self.op_close_detail().await,
            ToolsetsOp::RefreshDetail => self.load_detail().await,
            ToolsetsOp::ToggleProviderExpanded { provider } => {
                self.expanded = if self.expanded == provider {
                    String::new()
                } else {
                    provider
                };
                self.mark_dirty();
            }
            ToolsetsOp::SelectProvider { provider } => self.op_select_provider(provider).await,
            ToolsetsOp::SaveEnv { key, value } => self.op_save_env(key, value).await,
            ToolsetsOp::RequestDeleteEnv { key } => {
                self.pending_delete = key;
                self.mark_dirty();
            }
            ToolsetsOp::CancelDeleteEnv => {
                self.pending_delete.clear();
                self.mark_dirty();
            }
            ToolsetsOp::ConfirmDeleteEnv => self.op_confirm_delete().await,
            ToolsetsOp::RevealEnv { key } => self.op_reveal(key).await,
            ToolsetsOp::HideEnv { key } => {
                self.revealed.remove(&key);
                self.mark_dirty();
            }
            ToolsetsOp::RunPostSetup { key } => self.op_run_post_setup(key).await,
            ToolsetsOp::ClosePostSetup => {
                if let Some(handle) = self.poll.take() {
                    handle.abort();
                }
                self.post_setup = None;
                self.mark_dirty();
            }
            ToolsetsOp::PostSetupTick { toolset, status } => {
                self.on_post_setup_tick(toolset, status).await
            }
            ToolsetsOp::StartFixture => self.start_fixture(),
        }
    }

    fn start_fixture(&mut self) {
        self.abort_poll();
        self.api = Some(Api::Fixture(Arc::new(Mutex::new(fixture_state()))));
        self.wired_profile_id = None;
        self.toolsets = Vec::new();
        self.detail = None;
        self.detail_name = String::new();
        self.post_setup = None;
        self.revealed.clear();
        self.pending_delete.clear();
        self.toast = String::new();
        self.error_auth_stale = false;
        self.mark_dirty();
    }

    fn abort_poll(&mut self) {
        if let Some(handle) = self.poll.take() {
            handle.abort();
        }
    }

    fn no_connection(&mut self) {
        self.toast = "Connect to a dashboard first (Connect screen).".to_owned();
        self.mark_dirty();
    }

    async fn op_activate(&mut self, profile_id: String) {
        if matches!(self.api, Some(Api::Fixture(_))) {
            self.mark_dirty();
            return;
        }
        if self.api.is_some() && self.wired_profile_id.as_deref() == Some(profile_id.as_str()) {
            self.mark_dirty();
            return;
        }
        match connect_profile(&self.cfg, &mut self.profiles, &profile_id).await {
            Ok((rest, id)) => {
                self.api = Some(Api::Live(Arc::new(rest)));
                self.wired_profile_id = Some(id);
                self.list_error.clear();
                self.error_auth_stale = false;
            }
            Err((message, stale)) => {
                self.list_error = message;
                self.error_auth_stale = stale;
            }
        }
        self.mark_dirty();
    }

    /// Mobile `loadToolsets`: `GET api/tools/toolsets`.
    async fn load_list(&mut self) {
        let Some(api) = self.api.clone() else {
            return self.no_connection();
        };
        self.list_loading = true;
        self.list_error.clear();
        self.mark_dirty();
        match api.get_toolsets().await {
            Ok(list) => {
                self.toolsets = list;
                self.refresh_seq += 1;
            }
            Err(e) => self.list_error = format!("Failed to load toolsets: {e}"),
        }
        self.list_loading = false;
        self.mark_dirty();
    }

    /// Mobile `toggleToolset`: optimistic flip, PUT, revert + toast on
    /// failure, re-list on success (desktop rule — the server stays the
    /// source of truth).
    async fn op_toggle(&mut self, name: String) {
        let Some(api) = self.api.clone() else {
            return self.no_connection();
        };
        let Some(idx) = self.toolsets.iter().position(|t| t.name == name) else {
            return;
        };
        let original = self.toolsets[idx].enabled;
        self.toolsets[idx].enabled = !original;
        self.mark_dirty();
        match api.toggle(&name, !original).await {
            Ok(()) => self.load_list().await,
            Err(e) => {
                if let Some(t) = self.toolsets.iter_mut().find(|t| t.name == name) {
                    t.enabled = original;
                }
                self.toast = format!("Failed to toggle toolset: {e}");
                self.mark_dirty();
            }
        }
    }

    /// Mobile `setToolset` + `loadConfig`: drop everything from the previous
    /// toolset, then fetch the config.
    async fn op_open_detail(&mut self, name: String) {
        self.abort_poll();
        self.detail_name = name;
        self.detail = None;
        self.detail_error.clear();
        self.expanded.clear();
        self.selecting.clear();
        self.saving_env.clear();
        self.deleting_env.clear();
        self.pending_delete.clear();
        self.revealed.clear();
        self.post_setup = None;
        self.mark_dirty();
        self.load_detail().await;
    }

    /// Back to the list: the detail state is dropped and the list re-loads
    /// (a detail action may have changed a row's `configured` cue).
    async fn op_close_detail(&mut self) {
        self.abort_poll();
        self.detail_name.clear();
        self.detail = None;
        self.detail_error.clear();
        self.post_setup = None;
        self.revealed.clear();
        self.pending_delete.clear();
        self.mark_dirty();
        self.load_list().await;
    }

    /// Mobile `loadConfig`. The default expanded provider is claimed ONCE
    /// per detail view (`detail` was None on open) — refreshes keep the
    /// user's open/collapsed choice.
    async fn load_detail(&mut self) {
        let Some(api) = self.api.clone() else {
            return self.no_connection();
        };
        if self.detail_name.is_empty() {
            return;
        }
        let name = self.detail_name.clone();
        self.detail_loading = true;
        self.detail_error.clear();
        self.mark_dirty();
        match api.get_config(&name).await {
            Ok(cfg) => {
                if self.detail.is_none() {
                    self.expanded = cfg.default_expanded_provider().unwrap_or_default();
                }
                self.detail = Some(cfg);
                self.refresh_seq += 1;
            }
            Err(e) => self.detail_error = format!("Failed to load toolset config: {e}"),
        }
        self.detail_loading = false;
        self.mark_dirty();
    }

    /// Mobile `selectProvider`: one in flight at a time; success toast from
    /// `needs_nous_auth`; the config re-loads so the active cues refresh.
    async fn op_select_provider(&mut self, provider: String) {
        if !self.selecting.is_empty() {
            return;
        }
        let Some(api) = self.api.clone() else {
            return self.no_connection();
        };
        let name = self.detail_name.clone();
        self.selecting = provider.clone();
        self.mark_dirty();
        let result = api.select(&name, &provider).await;
        self.selecting.clear();
        match result {
            Ok(resp) => {
                self.toast = select_provider_toast(&provider, &resp);
                self.load_detail().await;
            }
            Err(e) => self.toast = format!("Failed to select backend: {e}"),
        }
        self.mark_dirty();
    }

    /// Mobile `saveEnvVar`: blank = no request. Success patches `is_set`
    /// from the server's answer (a server-side skip is never shown as set)
    /// and re-loads the config.
    async fn op_save_env(&mut self, key: String, value: String) {
        let Some(req) = env_save_request(&key, &value) else {
            return;
        };
        let Some(api) = self.api.clone() else {
            return self.no_connection();
        };
        let name = self.detail_name.clone();
        self.saving_env = key.clone();
        self.mark_dirty();
        let result = api.save_env(&name, &req).await;
        self.saving_env.clear();
        match result {
            Ok(resp) => {
                let skipped = resp.skipped.contains(&key);
                let is_set = !skipped && resp.is_set.get(&key).copied().unwrap_or(true);
                if let Some(cfg) = self.detail.as_mut() {
                    patch_env_is_set(cfg, &key, is_set);
                }
                self.toast = if skipped {
                    format!("Not saved {key}: skipped by the server")
                } else {
                    format!("Saved {key}")
                };
                self.load_detail().await;
            }
            Err(e) => self.toast = format!("Failed to save {key}: {e}"),
        }
        self.mark_dirty();
    }

    async fn op_confirm_delete(&mut self) {
        let key = std::mem::take(&mut self.pending_delete);
        if key.is_empty() {
            return;
        }
        let Some(api) = self.api.clone() else {
            return self.no_connection();
        };
        self.deleting_env = key.clone();
        self.mark_dirty();
        let result = api.delete_env(&key).await;
        self.deleting_env.clear();
        match result {
            Ok(()) => {
                self.revealed.remove(&key);
                if let Some(cfg) = self.detail.as_mut() {
                    patch_env_is_set(cfg, &key, false);
                }
                self.toast = format!("Cleared {key}");
                self.load_detail().await;
            }
            Err(e) => self.toast = format!("Failed to clear {key}: {e}"),
        }
        self.mark_dirty();
    }

    async fn op_reveal(&mut self, key: String) {
        let Some(api) = self.api.clone() else {
            return self.no_connection();
        };
        match api.reveal_env(&key).await {
            Ok(value) => {
                self.revealed.insert(key, value);
            }
            Err(e) => self.toast = format!("Failed to reveal {key}: {e}"),
        }
        self.mark_dirty();
    }

    /// Mobile `runPostSetup`: one run at a time; spawn, then the poll task.
    async fn op_run_post_setup(&mut self, key: String) {
        if self.post_setup.as_ref().is_some_and(|r| r.running) {
            return;
        }
        let Some(api) = self.api.clone() else {
            return self.no_connection();
        };
        let name = self.detail_name.clone();
        self.abort_poll();
        self.post_setup = Some(PostSetupRun {
            key: key.clone(),
            running: true,
            lines: Vec::new(),
            exit_code: None,
        });
        self.mark_dirty();
        match api.post_setup(&name, &key).await {
            Err(e) => {
                self.post_setup = None;
                self.toast = format!("Failed to start setup: {e}");
            }
            Ok(resp) if !resp.ok => {
                self.post_setup = None;
                self.toast = "Failed to start setup: spawn rejected".to_owned();
            }
            Ok(resp) => {
                let action = resp
                    .name
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| POST_SETUP_DEFAULT_ACTION.to_owned());
                let handle = tokio::spawn(poll_post_setup(api, action, name, self.ops_tx.clone()))
                    .abort_handle();
                self.poll = Some(handle);
            }
        }
        self.mark_dirty();
    }

    /// Mobile poll body: copy `lines` (kept when absent), `running`,
    /// `exit_code`; a terminal answer reloads the config (readiness pills).
    async fn on_post_setup_tick(&mut self, toolset: String, status: ActionStatusResponse) {
        if toolset != self.detail_name {
            return;
        }
        let Some(run) = self.post_setup.as_mut() else {
            return;
        };
        if let Some(lines) = status.lines {
            run.lines = lines;
        }
        run.running = status.running == Some(true);
        run.exit_code = status.exit_code;
        let done = !run.running;
        if done {
            self.poll = None;
            self.load_detail().await;
        }
        self.mark_dirty();
    }
}

// ── Smoke table entry (settings_smoke.rs) ───────────────────────────────────

/// The toolsets row of the `--settingssmoke` check table: the pure request
/// shapes (JSON bodies exactly as mobile sends them), the blank-skip rule,
/// the poll terminal rule, the readiness ladder and the list filter. The
/// REST path/method leg runs in the QML driver against the fixture
/// (`lastWriteCall` / `lastWriteBody`).
pub fn smoke_check() -> Result<(), String> {
    use serde_json::json;
    fn expect_eq(
        what: &str,
        got: serde_json::Value,
        want: serde_json::Value,
    ) -> Result<(), String> {
        if got == want {
            Ok(())
        } else {
            Err(format!("{what}: {got} != {want}"))
        }
    }
    expect_eq(
        "toggle body",
        serde_json::to_value(ToolsetToggleRequest {
            enabled: false,
            profile: None,
        })
        .map_err(|e| e.to_string())?,
        json!({"enabled": false}),
    )?;
    expect_eq(
        "provider body",
        serde_json::to_value(ToolsetProviderSelectRequest {
            provider: "exa".into(),
            profile: None,
        })
        .map_err(|e| e.to_string())?,
        json!({"provider": "exa"}),
    )?;
    if env_save_request("EXA_API_KEY", "  \t").is_some() {
        return Err("a blank env value produced a request (must be skipped)".to_owned());
    }
    let env = env_save_request("EXA_API_KEY", "k-test")
        .ok_or_else(|| "a non-blank env value was skipped".to_owned())?;
    expect_eq(
        "env body",
        serde_json::to_value(&env).map_err(|e| e.to_string())?,
        json!({"env": {"EXA_API_KEY": "k-test"}}),
    )?;
    expect_eq(
        "post-setup body",
        serde_json::to_value(ToolsetPostSetupRequest {
            key: "ddgs".into(),
            profile: None,
        })
        .map_err(|e| e.to_string())?,
        json!({"key": "ddgs"}),
    )?;
    let status = |running: Option<bool>| ActionStatusResponse {
        running,
        ..ActionStatusResponse::default()
    };
    if is_post_setup_terminal(&status(Some(true))) {
        return Err("a running action read as terminal".to_owned());
    }
    if !is_post_setup_terminal(&status(Some(false))) || !is_post_setup_terminal(&status(None)) {
        return Err("a finished or absent-running action did not read as terminal".to_owned());
    }
    let fixture = fixture_toolsets();
    let disabled: Vec<String> = filter_toolsets(&fixture, "", StatusFilter::Disabled)
        .into_iter()
        .map(|t| t.name)
        .collect();
    if disabled != ["browser"] {
        return Err(format!("disabled filter drifted: {disabled:?}"));
    }
    let web: ToolsetConfigResponse = serde_json::from_value(json!({
        "name": "web",
        "providers": [{"name": "firecrawl", "status": "needs_auth"}]
    }))
    .map_err(|e| e.to_string())?;
    let (text, kind) = provider_readiness(&web.providers[0]);
    if (text, kind) != ("Needs sign-in", StatusKind::Warning) {
        return Err(format!("readiness ladder drifted: {text} / {kind:?}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toolset(name: &str, label: Option<&str>, desc: Option<&str>, enabled: bool) -> Toolset {
        Toolset {
            name: name.to_owned(),
            label: label.map(str::to_owned),
            description: desc.map(str::to_owned),
            enabled,
            ..Toolset::default()
        }
    }

    #[test]
    fn smoke_table_row_is_green() {
        smoke_check().expect("toolsets smoke check");
    }

    #[test]
    fn status_filter_round_trips_and_matches() {
        for filter in [
            StatusFilter::All,
            StatusFilter::Enabled,
            StatusFilter::Disabled,
        ] {
            assert_eq!(StatusFilter::from_key(filter.key()), Some(filter));
        }
        assert_eq!(StatusFilter::from_key("bogus"), None);
        assert!(StatusFilter::All.matches(false));
        assert!(StatusFilter::Enabled.matches(true) && !StatusFilter::Enabled.matches(false));
        assert!(StatusFilter::Disabled.matches(false) && !StatusFilter::Disabled.matches(true));
    }

    #[test]
    fn title_prefers_label_else_capitalised_name() {
        assert_eq!(
            toolset_title(&toolset("web", Some("Web Search"), None, true)),
            "Web Search"
        );
        assert_eq!(
            toolset_title(&toolset("terminal", None, None, true)),
            "Terminal"
        );
    }

    #[test]
    fn filter_matches_name_label_description_case_insensitively() {
        let list = vec![
            toolset("web", Some("Web"), Some("Search pages"), true),
            toolset("browser", None, Some("Headless DRIVER"), false),
            toolset("terminal", None, None, true),
        ];
        let names = |q: &str, f: StatusFilter| -> Vec<String> {
            filter_toolsets(&list, q, f)
                .into_iter()
                .map(|t| t.name)
                .collect()
        };
        assert_eq!(names("", StatusFilter::All).len(), 3);
        assert_eq!(names("SEARCH", StatusFilter::All), ["web"]);
        assert_eq!(names("driver", StatusFilter::All), ["browser"]);
        assert_eq!(names("term", StatusFilter::All), ["terminal"]);
        assert_eq!(names("", StatusFilter::Disabled), ["browser"]);
        assert_eq!(names("web", StatusFilter::Disabled), Vec::<String>::new());
    }

    #[test]
    fn env_save_skips_blank_and_sends_one_pair() {
        assert!(env_save_request("K", "").is_none());
        assert!(env_save_request("K", " \n ").is_none());
        let req = env_save_request("K", "v").expect("non-blank");
        assert_eq!(req.env.len(), 1);
        assert_eq!(req.env.get("K").map(String::as_str), Some("v"));
        assert_eq!(req.profile, None);
    }

    #[test]
    fn post_setup_terminal_rule_matches_mobile() {
        let st = |r: Option<bool>| ActionStatusResponse {
            running: r,
            ..Default::default()
        };
        assert!(!is_post_setup_terminal(&st(Some(true))));
        assert!(is_post_setup_terminal(&st(Some(false))));
        assert!(is_post_setup_terminal(&st(None)));
    }

    #[test]
    fn readiness_uses_status_then_legacy_env_heuristic() {
        let p = |status: Option<&str>, set: &[bool]| ToolsetProvider {
            name: "p".into(),
            status: status.map(str::to_owned),
            env_vars: set
                .iter()
                .enumerate()
                .map(|(i, s)| hermes_proto::rest::ToolsetEnvVar {
                    key: format!("K{i}"),
                    is_set: *s,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        assert_eq!(
            provider_readiness(&p(Some("ready"), &[])),
            ("Ready", StatusKind::Success)
        );
        assert_eq!(
            provider_readiness(&p(Some("needs_keys"), &[true])),
            ("Needs keys", StatusKind::Warning)
        );
        assert_eq!(
            provider_readiness(&p(Some("needs_setup"), &[])),
            ("Needs setup", StatusKind::Warning)
        );
        // Legacy: no status → ready iff no env vars or all set.
        assert_eq!(
            provider_readiness(&p(None, &[])),
            ("Ready", StatusKind::Success)
        );
        assert_eq!(
            provider_readiness(&p(None, &[true, true])),
            ("Ready", StatusKind::Success)
        );
        assert_eq!(
            provider_readiness(&p(None, &[true, false])),
            ("Needs keys", StatusKind::Warning)
        );
        assert_eq!(
            provider_readiness(&p(Some("weird"), &[false])),
            ("Needs keys", StatusKind::Warning)
        );
    }

    #[test]
    fn select_toast_surfaces_the_nous_cue() {
        let plain = ToolsetProviderSelectResponse {
            ok: true,
            ..Default::default()
        };
        assert_eq!(select_provider_toast("exa", &plain), "Backend set to exa");
        let nous = ToolsetProviderSelectResponse {
            needs_nous_auth: true,
            ..plain
        };
        assert_eq!(
            select_provider_toast("firecrawl", &nous),
            "Backend set to firecrawl — needs Nous Portal sign-in to activate"
        );
    }

    #[test]
    fn env_is_set_patch_flips_only_the_named_key() {
        let mut cfg = fixture_state().configs.remove("web").expect("web fixture");
        patch_env_is_set(&mut cfg, "EXA_API_KEY", true);
        let exa = &cfg.providers[0].env_vars[0];
        assert!(exa.is_set);
        assert!(
            cfg.providers[1].env_vars[0].is_set,
            "untouched key stays set"
        );
        patch_env_is_set(&mut cfg, "FIRECRAWL_API_KEY", false);
        assert!(!cfg.providers[1].env_vars[0].is_set);
    }

    #[test]
    fn default_expanded_is_the_active_provider() {
        let cfg = fixture_state().configs.remove("web").expect("web fixture");
        assert_eq!(cfg.default_expanded_provider().as_deref(), Some("exa"));
    }

    #[test]
    fn post_setup_done_copy_matches_exit_code() {
        assert_eq!(post_setup_done_text(0), "Setup finished (exit 0)");
        assert_eq!(post_setup_done_text(2), "Setup failed (exit 2)");
    }

    #[test]
    fn fixture_engine_runs_post_setup_to_completion() {
        // Real engine task over the canned fixture: the spawn, the 1.2 s
        // poll loop and the terminal reload all run for real.
        let engine = ToolsetsEngine::with_config(ToolsetsEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        engine.refresh();
        engine.open_detail("web");
        engine.run_post_setup("ddgs");
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        let mut last: Option<ToolsetsSnapshot> = None;
        while std::time::Instant::now() < deadline {
            if let Ok(snap) = rx.lock().unwrap().recv_timeout(Duration::from_millis(100)) {
                let done = snap
                    .providers
                    .iter()
                    .any(|p| p.name == "duckduckgo" && p.installed);
                last = Some(snap);
                if done {
                    break;
                }
            }
        }
        let snap = last.expect("at least one snapshot");
        let ddg = snap
            .providers
            .iter()
            .find(|p| p.name == "duckduckgo")
            .expect("duckduckgo row");
        assert!(ddg.installed, "terminal reload re-read the config");
        assert!(!ddg.runner_running);
        assert_eq!(ddg.runner_done_text, "Setup finished (exit 0)");
        assert_eq!(
            snap.last_write_call,
            "POST api/tools/toolsets/web/post-setup"
        );
        assert_eq!(snap.last_write_body, r#"{"key":"ddgs"}"#);
    }
}
