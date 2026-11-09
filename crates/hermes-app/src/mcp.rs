//! MCP servers section engine (mobile #419: `ui/mcp/McpServersViewModel.kt`
//! runtime merge, `data/ws/McpRuntimeStatusDecoder.kt`,
//! `ui/mcp/McpJsonParser.kt` `McpHealthStatus.resolveForServer`).
//!
//! Read-only card list. Two sources, merged by server name:
//! * `GET api/mcp/servers` (REST, via `hermes_proto::rest`) — the configured
//!   list, secrets already omitted by the typed model;
//! * WS `mcp.servers.status` — the backend's cached runtime rows (status,
//!   needs_auth). It never connects or probes; a failure here is non-fatal.
//!
//! Evidence rule (mobile #419): a runtime row is authoritative; a server with
//! no runtime row never reads as connected. Add / test / delete / OAuth are
//! follow-up cards and are not wired here.
//!
//! Architecture is the plugins engine's (plugins.rs): ops enqueue on an
//! unbounded tokio channel, one task applies them serially, the flushed
//! snapshot goes out over an mpsc channel the GUI-thread bridge pumps. The
//! pure helpers at the top carry every derivation and are unit-tested here.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hermes_proto::methods::MCP_SERVERS_STATUS;
use hermes_proto::params::{McpServerRuntimeRow, McpServersStatusResult};
use hermes_proto::rest::{McpServerRow, RestClient, RestError};
use hermes_proto::ws::{CallbackSource, CredentialSource, WsClient, WsConfig};
use hermes_store::ProfileStore;
use serde_json::{Value, json};
use tokio::runtime::Runtime;
use tokio::sync::mpsc as tio_mpsc;

use crate::connect::AUTH_STALE_MESSAGE;
use crate::plugins::{WireAuth, rest_client_for};

/// Runtime rows are a cache read; a slow gateway must not hold the list.
const RUNTIME_TIMEOUT: Duration = Duration::from_secs(15);

// ── Pure derivations (no I/O; unit-tested) ─────────────────────────────────

/// Display state of one server card (mobile `McpHealthStatus`, runtime subset).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpState {
    NeedsAuth,
    Connected,
    Connecting,
    Failed,
    Disabled,
    NotConnected,
    Unknown,
}

impl McpState {
    /// Stable wire key the QML maps to a label.
    pub fn key(self) -> &'static str {
        match self {
            McpState::NeedsAuth => "needs_auth",
            McpState::Connected => "connected",
            McpState::Connecting => "connecting",
            McpState::Failed => "failed",
            McpState::Disabled => "disabled",
            McpState::NotConnected => "not_connected",
            McpState::Unknown => "unknown",
        }
    }

    /// Badge tone the QML maps to a theme token. Never `success` unless the
    /// runtime row says connected.
    pub fn tone(self) -> &'static str {
        match self {
            McpState::Connected => "success",
            McpState::NeedsAuth | McpState::Connecting => "warning",
            McpState::Failed => "error",
            McpState::NotConnected | McpState::Disabled | McpState::Unknown => "neutral",
        }
    }
}

/// Mobile `McpHealthStatus.resolveForServer`, runtime branch. `needs_auth`
/// wins; a connected row is healthy; `disabled` / `connecting` / `failed` map
/// to their own state; `configured` and `lazy` servers are never probed, so
/// they read as not connected rather than as an error. With no runtime row, a
/// config-disabled server is `Disabled`, anything else `Unknown`.
pub fn resolve_state(enabled: bool, runtime: Option<&McpServerRuntimeRow>) -> McpState {
    let Some(row) = runtime else {
        return if enabled {
            McpState::Unknown
        } else {
            McpState::Disabled
        };
    };
    if row.needs_auth {
        return McpState::NeedsAuth;
    }
    let status = row
        .status
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    if row.connected || status == "connected" {
        return McpState::Connected;
    }
    if row.disabled {
        return McpState::Disabled;
    }
    match status.as_str() {
        "disabled" => McpState::Disabled,
        "connecting" => McpState::Connecting,
        "failed" => McpState::Failed,
        "lazy" | "configured" => McpState::NotConnected,
        _ => McpState::Unknown,
    }
}

/// One merged server card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpCard {
    pub name: String,
    pub transport: String,
    pub enabled: bool,
    pub source: String,
    pub plugin: Option<String>,
    pub tools: Option<usize>,
    pub state: McpState,
    pub needs_auth: bool,
    pub error: String,
}

/// Merge the configured list with the runtime rows by name (mobile
/// `McpServersViewModel.runtimeStatus` lookup). Config order is kept; a
/// runtime-only row (no config entry) is appended so it is not hidden.
/// `runtime == None` means no evidence: configured servers fall back to
/// `resolve_state(_, None)`, never to "connected".
pub fn merge_cards(
    config: &[McpServerRow],
    runtime: Option<&[McpServerRuntimeRow]>,
) -> Vec<McpCard> {
    let runtime_rows = runtime.unwrap_or(&[]);
    let mut by_name: HashMap<&str, &McpServerRuntimeRow> = HashMap::new();
    for row in runtime_rows {
        let name = row.name.trim();
        if !name.is_empty() {
            by_name.entry(name).or_insert(row);
        }
    }

    let mut seen: HashSet<String> = HashSet::new();
    let mut cards = Vec::new();
    for server in config {
        let name = server.name.trim();
        if name.is_empty() || !seen.insert(name.to_owned()) {
            continue;
        }
        let runtime = by_name.get(name).copied();
        let state = resolve_state(server.enabled, runtime);
        cards.push(McpCard {
            name: name.to_owned(),
            transport: first_non_blank(
                runtime.and_then(|r| r.transport.as_deref()),
                server.transport.as_deref(),
            ),
            enabled: server.enabled,
            source: first_non_blank(
                runtime.and_then(|r| r.source.as_deref()),
                server.source.as_deref(),
            ),
            plugin: non_blank(
                runtime
                    .and_then(|r| r.plugin.as_deref())
                    .or(server.plugin.as_deref()),
            ),
            tools: runtime
                .map(|r| r.tools)
                .filter(|n| *n > 0)
                .and_then(|n| usize::try_from(n).ok())
                .or_else(|| server.tool_count()),
            state,
            needs_auth: runtime.is_some_and(|r| r.needs_auth),
            error: if state == McpState::Failed {
                server.error.clone().unwrap_or_default()
            } else {
                String::new()
            },
        });
    }

    for row in runtime_rows {
        let name = row.name.trim();
        if name.is_empty() || !seen.insert(name.to_owned()) {
            continue;
        }
        let state = resolve_state(!row.disabled, Some(row));
        cards.push(McpCard {
            name: name.to_owned(),
            transport: first_non_blank(row.transport.as_deref(), None),
            enabled: !row.disabled,
            source: first_non_blank(row.source.as_deref(), None),
            plugin: non_blank(row.plugin.as_deref()),
            tools: usize::try_from(row.tools).ok().filter(|n| *n > 0),
            state,
            needs_auth: row.needs_auth,
            error: String::new(),
        });
    }
    cards
}

fn non_blank(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

fn first_non_blank(primary: Option<&str>, fallback: Option<&str>) -> String {
    non_blank(primary)
        .or_else(|| non_blank(fallback))
        .unwrap_or_default()
}

/// The QML card row: a flat JSON object per server.
pub fn card_json(card: &McpCard) -> Value {
    json!({
        "name": card.name,
        "transport": card.transport,
        "enabled": card.enabled,
        "source": card.source,
        "plugin": card.plugin,
        "tools": card.tools,
        "state": card.state.key(),
        "tone": card.state.tone(),
        "needs_auth": card.needs_auth,
        "error": card.error,
    })
}

// ── Engine ─────────────────────────────────────────────────────────────────

/// Engine construction parameters (mirrors `PluginsEngineConfig`).
#[derive(Default)]
pub struct McpEngineConfig {
    pub profiles_dir: Option<PathBuf>,
}

/// One published state of the screen.
#[derive(Debug, Clone, Default)]
pub struct McpSnapshot {
    pub servers_json: String,
    pub loading: bool,
    pub error: String,
    pub error_auth_stale: bool,
    /// Non-empty when the runtime read failed; the list still shows config state.
    pub runtime_error: String,
    /// True when the last runtime read succeeded.
    pub runtime_known: bool,
    pub refresh_seq: u64,
}

enum McpOp {
    Activate(String),
    Refresh,
}

/// GUI-thread handle: ops enqueue, snapshots pump (plugins.rs shape).
pub struct McpEngine {
    rx: Arc<Mutex<mpsc::Receiver<McpSnapshot>>>,
    ops: tio_mpsc::UnboundedSender<McpOp>,
    _rt: Runtime,
}

impl McpEngine {
    pub fn with_config(cfg: McpEngineConfig) -> Self {
        let (snapshot_tx, rx) = mpsc::channel();
        let (ops_tx, ops_rx) = tio_mpsc::unbounded_channel();
        let rt = Runtime::new().expect("tokio runtime for the mcp engine");
        // Hermetic --selftest: no engine task (plugins parity).
        if !std::env::args().any(|arg| arg == "--selftest") {
            let task = EngineTask::new(cfg, ops_rx, snapshot_tx);
            rt.spawn(task.run());
        }
        McpEngine {
            rx: Arc::new(Mutex::new(rx)),
            ops: ops_tx,
            _rt: rt,
        }
    }

    pub fn receiver(&self) -> Arc<Mutex<mpsc::Receiver<McpSnapshot>>> {
        self.rx.clone()
    }

    fn send(&self, op: McpOp) {
        let _ = self.ops.send(op);
    }

    /// Attach to a saved connection profile (empty = the selected one).
    pub fn activate(&self, profile_id: &str) {
        self.send(McpOp::Activate(profile_id.to_owned()));
    }

    /// Re-read the config list and the runtime rows.
    pub fn refresh(&self) {
        self.send(McpOp::Refresh);
    }
}

struct EngineTask {
    cfg: McpEngineConfig,
    inbox: tio_mpsc::UnboundedReceiver<McpOp>,
    snapshot_tx: mpsc::Sender<McpSnapshot>,
    profiles: Option<ProfileStore>,
    rest: Option<RestClient>,
    ws: Option<WsClient>,
    wired_profile_id: Option<String>,
    config: Vec<McpServerRow>,
    runtime: Option<Vec<McpServerRuntimeRow>>,
    runtime_error: String,
    loading: bool,
    error: String,
    error_auth_stale: bool,
    refresh_seq: u64,
    dirty: bool,
}

impl EngineTask {
    fn new(
        cfg: McpEngineConfig,
        inbox: tio_mpsc::UnboundedReceiver<McpOp>,
        snapshot_tx: mpsc::Sender<McpSnapshot>,
    ) -> Self {
        EngineTask {
            cfg,
            inbox,
            snapshot_tx,
            profiles: None,
            rest: None,
            ws: None,
            wired_profile_id: None,
            config: Vec::new(),
            runtime: None,
            runtime_error: String::new(),
            loading: false,
            error: String::new(),
            error_auth_stale: false,
            refresh_seq: 0,
            dirty: false,
        }
    }

    async fn run(mut self) {
        while let Some(op) = self.inbox.recv().await {
            match op {
                McpOp::Activate(profile_id) => self.op_activate(profile_id).await,
                McpOp::Refresh => self.op_refresh().await,
            }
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

    fn snapshot(&self) -> McpSnapshot {
        let cards = merge_cards(&self.config, self.runtime.as_deref());
        McpSnapshot {
            servers_json: Value::Array(cards.iter().map(card_json).collect()).to_string(),
            loading: self.loading,
            error: self.error.clone(),
            error_auth_stale: self.error_auth_stale,
            runtime_error: self.runtime_error.clone(),
            runtime_known: self.runtime.is_some(),
            refresh_seq: self.refresh_seq,
        }
    }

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
        self.config.clear();
        self.runtime = None;
        self.runtime_error.clear();
        self.error.clear();
        self.error_auth_stale = false;
        self.dirty = true;
        self.op_refresh().await;
    }

    /// Config list (REST) then runtime rows (WS). A failed config read keeps
    /// the previous list; a failed runtime read clears the runtime evidence so
    /// no card keeps a stale "connected".
    async fn op_refresh(&mut self) {
        let Some(rest) = self.rest.as_ref() else {
            self.error = "Connect to a dashboard first (Connect screen).".to_owned();
            self.dirty = true;
            return;
        };
        self.loading = true;
        self.dirty = true;
        match rest.get_mcp_servers().await {
            Ok(resp) => {
                self.config = resp.servers;
                self.error.clear();
                self.error_auth_stale = false;
            }
            Err(err) => {
                self.error = if matches!(err, RestError::AuthExpired { .. }) {
                    self.error_auth_stale = true;
                    AUTH_STALE_MESSAGE.to_owned()
                } else {
                    format!("Failed to load MCP servers: {err}")
                };
            }
        }
        self.runtime = None;
        self.runtime_error = match self.ws.as_ref() {
            None => "Connect to a dashboard first (Connect screen).".to_owned(),
            Some(ws) => match ws
                .call_with_options(MCP_SERVERS_STATUS.name, json!({}), RUNTIME_TIMEOUT, true)
                .await
            {
                Ok(value) => match serde_json::from_value::<McpServersStatusResult>(value) {
                    Ok(result) => {
                        self.runtime = Some(result.servers);
                        String::new()
                    }
                    Err(err) => format!("Runtime status unreadable: {err}"),
                },
                Err(err) => format!("Runtime status unavailable: {err}"),
            },
        };
        self.loading = false;
        self.refresh_seq += 1;
        self.dirty = true;
    }
}

// ── Smoke (`--settingssmoke` table row) ────────────────────────────────────

/// Pure derivation check: the evidence rule, the merge, and the wire row.
pub fn smoke_check() -> Result<(), String> {
    let config: Vec<McpServerRow> = serde_json::from_value(json!([
        {"name": "docs", "transport": "http", "enabled": true, "tools": ["a", "b"]},
        {"name": "ledger", "transport": "stdio", "enabled": true, "source": "plugin", "plugin": "ledger"},
        {"name": "off", "enabled": false},
        {"name": "silent", "enabled": true}
    ]))
    .map_err(|e| format!("config decode: {e}"))?;
    let runtime: McpServersStatusResult = serde_json::from_value(json!({
        "servers": [
            {"name": "docs", "tools": 2, "connected": true, "status": "connected"},
            {"name": "ledger", "status": "failed", "needs_auth": true, "plugin": "ledger"}
        ],
        "checked_at": 1
    }))
    .map_err(|e| format!("runtime decode: {e}"))?;

    let cards = merge_cards(&config, Some(&runtime.servers));
    let find = |name: &str| {
        cards
            .iter()
            .find(|c| c.name == name)
            .ok_or_else(|| format!("missing card {name}"))
    };
    let docs = find("docs")?;
    if docs.state != McpState::Connected || docs.tools != Some(2) {
        return Err(format!("docs: {:?} tools {:?}", docs.state, docs.tools));
    }
    let ledger = find("ledger")?;
    if ledger.state != McpState::NeedsAuth || !ledger.needs_auth {
        return Err(format!(
            "ledger must read needs_auth, got {:?}",
            ledger.state
        ));
    }
    if find("off")?.state != McpState::Disabled {
        return Err("config-disabled server without runtime must read disabled".into());
    }
    if find("silent")?.state != McpState::Unknown {
        return Err("no runtime evidence must never read as connected".into());
    }

    let no_evidence = merge_cards(&config, None);
    if no_evidence.iter().any(|c| c.state == McpState::Connected) {
        return Err("a failed runtime read must not mark anything connected".into());
    }

    let row = card_json(docs);
    if row["state"] != "connected" || row["tone"] != "success" || row["tools"] != 2 {
        return Err(format!("card wire row: {row}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runtime(status: &str) -> McpServerRuntimeRow {
        McpServerRuntimeRow {
            name: "s".into(),
            status: Some(status.into()),
            ..McpServerRuntimeRow::default()
        }
    }

    #[test]
    fn needs_auth_wins_over_every_status() {
        let row = McpServerRuntimeRow {
            needs_auth: true,
            connected: true,
            ..runtime("connected")
        };
        assert_eq!(resolve_state(true, Some(&row)), McpState::NeedsAuth);
    }

    #[test]
    fn runtime_statuses_map_to_their_own_states() {
        assert_eq!(
            resolve_state(true, Some(&runtime("connected"))),
            McpState::Connected
        );
        assert_eq!(
            resolve_state(true, Some(&runtime("connecting"))),
            McpState::Connecting
        );
        assert_eq!(
            resolve_state(true, Some(&runtime("failed"))),
            McpState::Failed
        );
        assert_eq!(
            resolve_state(true, Some(&runtime("disabled"))),
            McpState::Disabled
        );
        assert_eq!(
            resolve_state(true, Some(&runtime("lazy"))),
            McpState::NotConnected
        );
        assert_eq!(
            resolve_state(true, Some(&runtime("configured"))),
            McpState::NotConnected
        );
        assert_eq!(
            resolve_state(true, Some(&runtime("weird"))),
            McpState::Unknown
        );
    }

    #[test]
    fn connected_flag_is_healthy_even_without_status_text() {
        let row = McpServerRuntimeRow {
            connected: true,
            ..McpServerRuntimeRow::default()
        };
        assert_eq!(resolve_state(true, Some(&row)), McpState::Connected);
    }

    #[test]
    fn no_runtime_row_is_never_connected() {
        assert_eq!(resolve_state(true, None), McpState::Unknown);
        assert_eq!(resolve_state(false, None), McpState::Disabled);
    }

    #[test]
    fn only_connected_is_success_tone() {
        for state in [
            McpState::NeedsAuth,
            McpState::Connecting,
            McpState::Failed,
            McpState::Disabled,
            McpState::NotConnected,
            McpState::Unknown,
        ] {
            assert_ne!(state.tone(), "success", "{state:?}");
        }
        assert_eq!(McpState::Connected.tone(), "success");
    }

    #[test]
    fn merge_keeps_config_order_and_appends_runtime_only_rows() {
        let config: Vec<McpServerRow> =
            serde_json::from_value(json!([{"name": "a"}, {"name": " "}, {"name": "b"}])).unwrap();
        let rows = vec![
            McpServerRuntimeRow {
                name: "extra".into(),
                ..McpServerRuntimeRow::default()
            },
            McpServerRuntimeRow {
                name: "b".into(),
                status: Some("failed".into()),
                ..McpServerRuntimeRow::default()
            },
        ];
        let cards = merge_cards(&config, Some(&rows));
        let names: Vec<&str> = cards.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["a", "b", "extra"]);
        assert_eq!(cards[1].state, McpState::Failed);
    }

    #[test]
    fn failed_card_carries_config_error_only_when_failed() {
        let config: Vec<McpServerRow> =
            serde_json::from_value(json!([{"name": "a", "error": "boom"}])).unwrap();
        let cards = merge_cards(&config, None);
        assert_eq!(cards[0].error, "");
        let rows = vec![runtime_named("a", "failed")];
        assert_eq!(merge_cards(&config, Some(&rows))[0].error, "boom");
    }

    fn runtime_named(name: &str, status: &str) -> McpServerRuntimeRow {
        McpServerRuntimeRow {
            name: name.into(),
            status: Some(status.into()),
            ..McpServerRuntimeRow::default()
        }
    }

    #[test]
    fn smoke_check_passes() {
        smoke_check().expect("mcp smoke derivations");
    }
}
