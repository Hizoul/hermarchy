//! The providers + credentials-pool engine (E3.8) — one tokio task, one inbox
//! channel, PURE REST (no change-push events exist for either surface).
//!
//! Port of the mobile Providers engine (`ProvidersViewModel.kt`) and the
//! credential-pool slice of `SystemViewModel.kt` (`:80-82` form defaults,
//! `:255-262` load, `:520-582` add/remove). The trace lives in
//! docs/protocol-notes.md §"Providers + credentials section (E3.8)". Split
//! follows `config.rs` / `logs.rs`: ALL logic lives here (Qt-free); the QObject
//! in `crate::providers_bridge` only binds snapshots and forwards commands.
//!
//! Secret hygiene: the pool API key arrives in [`ProvidersOp::AddCredential`]
//! and leaves in the POST body; it is never stored, never snapshotted, never
//! logged (the op enum deliberately has no `Debug` derive). The engine keeps
//! only the masked `token_preview`.
//!
//! Poll cadence: the device-code poll is a `tokio::select!` deadline that is
//! armed ONLY while a session is POLLING and disarmed on every terminal
//! transition, cancel, dismiss, or profile switch.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use hermes_proto::rest::model::LenientPrimitive;
use hermes_proto::rest::{
    AuthMode, CredentialPoolAddRequest, CredentialPoolResponse, OAuthPollResponse, OAuthProvider,
    OAuthProviderStatus, OAuthStartResponse, OAuthSubmitRequest, OAuthSubmitResponse, RestClient,
    RestError, ServerEndpoint,
};
use hermes_store::{ProfileAuthMode, ProfileStore};
use tokio::runtime::Runtime;
use tokio::sync::mpsc as tio_mpsc;
use tokio::time::Instant;

use crate::connect::AUTH_STALE_MESSAGE;

// ── Wire paths (one place; the smoke fixture records the same labels) ───────

pub const PROVIDERS_PATH: &str = "api/providers/oauth";
pub const POOL_PATH: &str = "api/credentials/pool";
const NO_CLIENT_MESSAGE: &str = "Connect to a dashboard first (Connect screen).";
const FIXTURE_SESSION: &str = "fixture-session";

pub fn provider_path(id: &str) -> String {
    format!("{PROVIDERS_PATH}/{id}")
}

pub fn start_path(id: &str) -> String {
    format!("{PROVIDERS_PATH}/{id}/start")
}

pub fn submit_path(id: &str) -> String {
    format!("{PROVIDERS_PATH}/{id}/submit")
}

pub fn poll_path(id: &str, session_id: &str) -> String {
    format!("{PROVIDERS_PATH}/{id}/poll/{session_id}")
}

pub fn session_cancel_path(session_id: &str) -> String {
    format!("{PROVIDERS_PATH}/sessions/{session_id}")
}

pub fn pool_entry_path(provider: &str, index: i64) -> String {
    format!("{POOL_PATH}/{provider}/{index}")
}

/// `"METHOD path"` — the fixture's recorded call label (smoke assertions).
pub fn call(method: &str, path: &str) -> String {
    format!("{method} {path}")
}

// ── Pure core — no Qt, no tokio types in the public surface, unit-tested ────

/// Mobile default poll cadence (`pollInterval ?: 5`).
pub const DEFAULT_POLL_SECS: i64 = 5;

/// The re-auth flow phase (mobile `OAuthFlowPhase`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FlowPhase {
    #[default]
    Idle,
    Starting,
    /// pkce: browser opened, waiting for the pasted callback code.
    WaitingCode,
    /// device_code: user code shown, background poll running.
    Polling,
    /// terminal success.
    Done,
    /// terminal failure; the message is shown inline and dismissed by Close.
    Error,
    /// external provider: show the CLI setup command (no network call).
    ShowCli,
}

impl FlowPhase {
    /// Wire name the QML page switches on.
    pub fn as_str(self) -> &'static str {
        match self {
            FlowPhase::Idle => "idle",
            FlowPhase::Starting => "starting",
            FlowPhase::WaitingCode => "waiting_code",
            FlowPhase::Polling => "polling",
            FlowPhase::Done => "done",
            FlowPhase::Error => "error",
            FlowPhase::ShowCli => "show_cli",
        }
    }
}

/// `POST …/start` answers a flow-keyed shape; mobile maps pkce→WAITING_CODE,
/// device_code→POLLING and anything else→IDLE (desktop surfaces the unknown
/// shape as an inline ERROR instead — protocol-notes delta).
pub fn phase_for_start(flow: &str) -> FlowPhase {
    match flow {
        "pkce" => FlowPhase::WaitingCode,
        "device_code" => FlowPhase::Polling,
        _ => FlowPhase::Idle,
    }
}

/// What one poll answer does to the flow (mobile `pollSession`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PollStep {
    /// Still waiting — keep the cadence armed.
    Continue,
    /// Terminal success.
    Approved,
    /// Terminal failure (`denied` / `expired` / `error`).
    Failed,
}

pub fn poll_step(status: &str) -> PollStep {
    match status {
        "approved" => PollStep::Approved,
        "denied" | "expired" | "error" => PollStep::Failed,
        _ => PollStep::Continue,
    }
}

/// Poll delay from the server's `poll_interval`: mobile uses
/// `(pollInterval ?: 5)` seconds. Desktop floors it at one second so a bogus
/// `0` cannot spin the engine (protocol-notes delta).
pub fn poll_interval(secs: Option<i64>) -> Duration {
    Duration::from_secs(secs.unwrap_or(DEFAULT_POLL_SECS).max(1).unsigned_abs())
}

/// Open the flow URL only when it is a plain http(s) URL. Mobile hands any
/// string to an Intent; desktop refuses `file:`/`javascript:`/whitespace tricks.
pub fn is_safe_auth_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let rest = if lower.starts_with("https://") {
        &url["https://".len()..]
    } else if lower.starts_with("http://") {
        &url["http://".len()..]
    } else {
        return false;
    };
    !rest.is_empty() && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Mobile `formatExpiry`: `"m min ss"` or `"ss"`; empty when unknown.
pub fn format_expiry(seconds: Option<i64>) -> String {
    match seconds {
        None => String::new(),
        Some(s) => {
            let (m, r) = (s / 60, s % 60);
            if m > 0 {
                format!("{m} min {r}s")
            } else {
                format!("{r}s")
            }
        }
    }
}

/// Mobile `deviceStatusLabel`; `None` means "no status line".
pub fn device_status_label(status: &str) -> Option<&'static str> {
    match status {
        "pending" => Some("Waiting for authorization…"),
        "approved" => Some("Approved"),
        "denied" => Some("Denied"),
        "expired" => Some("Expired"),
        "error" => Some("Error"),
        _ => None,
    }
}

/// Mobile `providerStatusLabel` (ProvidersScreen.kt:508-513).
pub fn provider_status_label(provider: &OAuthProvider) -> &'static str {
    if provider.status.logged_in {
        "Connected"
    } else if provider.flow_is_external() {
        "External — connect via CLI"
    } else {
        "Not connected"
    }
}

/// Which action a provider row shows (mobile `ProviderCard`, first match
/// wins): `in_progress` (any active flow disables every row), `disconnect`,
/// `hint` (logged in, not disconnectable), `how_to_connect` (external),
/// `connect`.
pub fn row_action(provider: &OAuthProvider, flow_active: bool) -> &'static str {
    if flow_active {
        "in_progress"
    } else if provider.status.logged_in {
        if provider.disconnectable {
            "disconnect"
        } else {
            "hint"
        }
    } else if provider.flow_is_external() {
        "how_to_connect"
    } else {
        "connect"
    }
}

/// Mobile treats every phase except IDLE and DONE as "in progress"
/// (ProvidersScreen.kt:160) — including the SHOW_CLI panel.
pub fn flow_is_active(phase: FlowPhase) -> bool {
    !matches!(phase, FlowPhase::Idle | FlowPhase::Done)
}

/// Hint text for the `hint` action: `disconnect_hint`, plus the command when
/// the server sends one (desktop renders it; mobile does not — delta).
pub fn hint_text(provider: &OAuthProvider) -> String {
    let hint = provider.disconnect_hint.clone().unwrap_or_default();
    match provider
        .disconnect_command
        .as_deref()
        .filter(|c| !c.is_empty())
    {
        Some(cmd) if hint.is_empty() => format!("Run: {cmd}"),
        Some(cmd) => format!("{hint}\nRun: {cmd}"),
        None => hint,
    }
}

/// One credential-pool row, flattened from `providers[].entries[]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolRow {
    pub provider: String,
    /// The DELETE path index; `-1` when the entry carries none.
    pub index: i64,
    /// False when the entry has no index — listed, never removable.
    pub removable: bool,
    /// Mobile `entry.label ?: "(API key <index>)"`.
    pub label: String,
    /// Masked preview only (`…last4`); the full credential never comes back.
    pub token_preview: String,
    pub auth_type: String,
    pub last_status: String,
}

pub fn flatten_pool(resp: &CredentialPoolResponse) -> Vec<PoolRow> {
    let mut rows = Vec::new();
    for group in resp.providers.iter().flatten() {
        let provider = group.provider.clone().unwrap_or_default();
        for entry in group.entries.iter().flatten() {
            rows.push(PoolRow {
                provider: provider.clone(),
                index: entry.index.unwrap_or(-1),
                removable: entry.index.is_some(),
                label: entry
                    .label
                    .clone()
                    .unwrap_or_else(|| format!("(API key {})", entry.index.unwrap_or(0))),
                token_preview: entry.token_preview.clone().unwrap_or_default(),
                auth_type: entry.auth_type.clone().unwrap_or_default(),
                last_status: entry.last_status.clone().unwrap_or_default(),
            });
        }
    }
    rows
}

/// Build the add-credential body (mobile `addCredential` validation). The key
/// is trimmed at both ends (a pasted key never carries meaningful edge
/// whitespace); a blank label becomes `None`, as on mobile.
pub fn pool_add_request(
    provider: &str,
    api_key: &str,
    label: &str,
) -> Result<CredentialPoolAddRequest, String> {
    let provider = provider.trim();
    if provider.is_empty() {
        return Err("Provider is required.".to_owned());
    }
    let api_key = api_key.trim();
    if api_key.is_empty() {
        return Err("Key/token is required".to_owned());
    }
    let label = label.trim();
    Ok(CredentialPoolAddRequest {
        provider: provider.to_owned(),
        api_key: api_key.to_owned(),
        label: (!label.is_empty()).then(|| label.to_owned()),
    })
}

/// Masked preview of a key: `…` + its last four characters. Used only by the
/// fixture pool; the real preview is server-produced.
pub fn token_preview(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    let tail: String = chars[chars.len().saturating_sub(4)..].iter().collect();
    format!("…{tail}")
}

/// Map a transport error to (user message, auth-stale?). Mobile's
/// `NetworkError` messages prefer the server's `detail`; `AuthExpired`
/// carries the shared stale-token copy.
pub fn describe(error: &RestError) -> (String, bool) {
    match error {
        RestError::AuthExpired { .. } => (AUTH_STALE_MESSAGE.to_owned(), true),
        RestError::Connection { message }
        | RestError::Http { message, .. }
        | RestError::Decode { message }
        | RestError::Endpoint { message }
        | RestError::Input { message } => (message.clone(), false),
        RestError::Redirect { .. } => (error.to_string(), false),
    }
}

// ── Rendered snapshot (engine → bridge) ─────────────────────────────────────

/// One OAuth provider row (parallel-array source for the bridge).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderRow {
    pub id: String,
    pub name: String,
    pub flow: String,
    pub status_label: String,
    /// `"success"` when connected, else `"warning"` (mobile status colors).
    pub tone: String,
    pub source_label: String,
    pub action: String,
    pub hint: String,
    pub cli_command: String,
}

/// The re-auth flow panel's state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FlowView {
    pub phase: String,
    pub provider_id: String,
    pub provider_name: String,
    /// Empty unless the server's URL passed [`is_safe_auth_url`].
    pub auth_url: String,
    pub user_code: String,
    pub verification_url: String,
    pub expires_text: String,
    pub status: String,
    pub status_label: String,
    pub error: String,
    pub cli_command: String,
    pub code_input: String,
}

/// Everything the Providers bridge renders.
#[derive(Debug, Clone, Default)]
pub struct ProvidersSnapshot {
    pub providers: Vec<ProviderRow>,
    pub loading: bool,
    pub error: String,
    pub error_auth_stale: bool,
    pub acting_id: String,
    pub toast: String,
    pub flow: FlowView,
    pub pool: Vec<PoolRow>,
    pub pool_loading: bool,
    pub pool_adding: bool,
    pub pool_error: String,
    /// Bumps once per accepted add — the QML form clears its key field on it.
    pub pool_added_seq: u64,
    /// Completed `refresh` passes (the smoke's load proof).
    pub refresh_seq: u64,
    /// Fixture-mode only: the last REST call label (`"METHOD path"`).
    pub last_call: String,
}

// ── Engine ops (bridge → engine) ────────────────────────────────────────────

/// Deliberately NOT `Debug`: `AddCredential` carries a live API key.
pub enum ProvidersOp {
    Activate {
        profile_id: String,
    },
    Refresh,
    StartFlow {
        provider_id: String,
    },
    SetCodeInput {
        code: String,
    },
    SubmitCode,
    CancelFlow,
    DismissFlow,
    Disconnect {
        provider_id: String,
    },
    AddCredential {
        provider: String,
        api_key: String,
        label: String,
    },
    RemoveCredential {
        provider: String,
        index: i64,
    },
    ClearToast,
    /// --settingssmoke: canned in-memory REST, no sockets, no stores.
    StartFixture,
}

#[derive(Default)]
pub struct ProvidersEngineConfig {
    pub profiles_dir: Option<PathBuf>,
}

/// GUI-thread handle: ops enqueue, snapshots pump.
pub struct ProvidersEngine {
    rx: Arc<Mutex<mpsc::Receiver<ProvidersSnapshot>>>,
    ops: tio_mpsc::UnboundedSender<ProvidersOp>,
    _rt: Runtime,
}

impl ProvidersEngine {
    pub fn with_config(cfg: ProvidersEngineConfig) -> Self {
        let (snapshot_tx, rx) = mpsc::channel();
        let (ops_tx, ops_rx) = tio_mpsc::unbounded_channel();
        let rt = Runtime::new().expect("tokio runtime for the providers engine");
        // Hermetic --selftest: no engine task (config/logs parity).
        if !std::env::args().any(|arg| arg == "--selftest") {
            rt.spawn(EngineTask::new(cfg, ops_rx, snapshot_tx).run());
        }
        ProvidersEngine {
            rx: Arc::new(Mutex::new(rx)),
            ops: ops_tx,
            _rt: rt,
        }
    }

    pub fn receiver(&self) -> Arc<Mutex<mpsc::Receiver<ProvidersSnapshot>>> {
        self.rx.clone()
    }

    fn send(&self, op: ProvidersOp) {
        let _ = self.ops.send(op);
    }

    pub fn activate(&self, profile_id: &str) {
        self.send(ProvidersOp::Activate {
            profile_id: profile_id.to_owned(),
        });
    }

    pub fn refresh(&self) {
        self.send(ProvidersOp::Refresh);
    }

    pub fn start_flow(&self, provider_id: &str) {
        self.send(ProvidersOp::StartFlow {
            provider_id: provider_id.to_owned(),
        });
    }

    pub fn set_code_input(&self, code: &str) {
        self.send(ProvidersOp::SetCodeInput {
            code: code.to_owned(),
        });
    }

    pub fn submit_code(&self) {
        self.send(ProvidersOp::SubmitCode);
    }

    pub fn cancel_flow(&self) {
        self.send(ProvidersOp::CancelFlow);
    }

    pub fn dismiss_flow(&self) {
        self.send(ProvidersOp::DismissFlow);
    }

    pub fn disconnect(&self, provider_id: &str) {
        self.send(ProvidersOp::Disconnect {
            provider_id: provider_id.to_owned(),
        });
    }

    pub fn add_credential(&self, provider: &str, api_key: &str, label: &str) {
        self.send(ProvidersOp::AddCredential {
            provider: provider.to_owned(),
            api_key: api_key.to_owned(),
            label: label.to_owned(),
        });
    }

    pub fn remove_credential(&self, provider: &str, index: i64) {
        self.send(ProvidersOp::RemoveCredential {
            provider: provider.to_owned(),
            index,
        });
    }

    pub fn clear_toast(&self) {
        self.send(ProvidersOp::ClearToast);
    }

    pub fn start_fixture(&self) {
        self.send(ProvidersOp::StartFixture);
    }
}

// ── The engine task (serial inbox + poll deadline) ──────────────────────────

#[derive(Default)]
struct FlowState {
    phase: FlowPhase,
    provider_id: String,
    provider_name: String,
    auth_url: String,
    user_code: String,
    verification_url: String,
    expires_text: String,
    session_id: String,
    cli_command: String,
    code_input: String,
    status: String,
    error: String,
}

struct EngineTask {
    fixture: bool,
    cfg: ProvidersEngineConfig,
    inbox: tio_mpsc::UnboundedReceiver<ProvidersOp>,
    snapshot_tx: mpsc::Sender<ProvidersSnapshot>,
    profiles: Option<ProfileStore>,
    rest: Option<RestClient>,
    wired_profile_id: Option<String>,
    providers: Vec<OAuthProvider>,
    loading: bool,
    error: String,
    error_auth_stale: bool,
    acting_id: String,
    toast: String,
    flow: FlowState,
    /// Armed only while a device-code session is POLLING.
    poll_at: Option<Instant>,
    poll_every: Duration,
    pool: Vec<PoolRow>,
    pool_loading: bool,
    pool_adding: bool,
    pool_error: String,
    pool_added_seq: u64,
    refresh_seq: u64,
    last_call: String,
    fixture_poll_count: u32,
    dirty: bool,
}

impl EngineTask {
    fn new(
        cfg: ProvidersEngineConfig,
        inbox: tio_mpsc::UnboundedReceiver<ProvidersOp>,
        snapshot_tx: mpsc::Sender<ProvidersSnapshot>,
    ) -> Self {
        EngineTask {
            fixture: false,
            cfg,
            inbox,
            snapshot_tx,
            profiles: None,
            rest: None,
            wired_profile_id: None,
            providers: Vec::new(),
            loading: false,
            error: String::new(),
            error_auth_stale: false,
            acting_id: String::new(),
            toast: String::new(),
            flow: FlowState::default(),
            poll_at: None,
            poll_every: Duration::from_secs(DEFAULT_POLL_SECS as u64),
            pool: Vec::new(),
            pool_loading: false,
            pool_adding: false,
            pool_error: String::new(),
            pool_added_seq: 0,
            refresh_seq: 0,
            last_call: String::new(),
            fixture_poll_count: 0,
            dirty: true,
        }
    }

    async fn run(mut self) {
        loop {
            let poll_due = self.poll_at;
            tokio::select! {
                op = self.inbox.recv() => match op {
                    Some(op) => self.handle_op(op).await,
                    None => break,
                },
                () = sleep_until_opt(poll_due) => self.poll_tick().await,
            }
            self.flush();
        }
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    fn has_client(&self) -> bool {
        self.fixture || self.rest.is_some()
    }

    fn rest(&self) -> &RestClient {
        self.rest.as_ref().expect("client checked by the caller")
    }

    /// Fixture-mode call label (the smoke's exact method+path assertion).
    /// Only the mutating/flow calls are recorded; the catalog and pool
    /// refresh GETs are not, so the label names the last action taken.
    fn record(&mut self, call_label: String) {
        if self.fixture {
            self.last_call = call_label;
        }
    }

    fn arm_poll(&mut self, after: Duration) {
        self.poll_every = after;
        self.poll_at = Some(Instant::now() + after);
    }

    fn stop_polling(&mut self) {
        self.poll_at = None;
    }

    fn flush(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let flow_active = flow_is_active(self.flow.phase);
        let providers = self
            .providers
            .iter()
            .map(|p| ProviderRow {
                id: p.id.clone(),
                name: p.name.clone(),
                flow: p.flow.clone(),
                status_label: provider_status_label(p).to_owned(),
                tone: if p.status.logged_in {
                    "success"
                } else {
                    "warning"
                }
                .to_owned(),
                source_label: p.status.source_label.clone().unwrap_or_default(),
                action: row_action(p, flow_active).to_owned(),
                hint: hint_text(p),
                cli_command: p.cli_command.clone(),
            })
            .collect();
        let f = &self.flow;
        let snapshot = ProvidersSnapshot {
            providers,
            loading: self.loading,
            error: self.error.clone(),
            error_auth_stale: self.error_auth_stale,
            acting_id: self.acting_id.clone(),
            toast: self.toast.clone(),
            flow: FlowView {
                phase: f.phase.as_str().to_owned(),
                provider_id: f.provider_id.clone(),
                provider_name: f.provider_name.clone(),
                auth_url: f.auth_url.clone(),
                user_code: f.user_code.clone(),
                verification_url: f.verification_url.clone(),
                expires_text: f.expires_text.clone(),
                status: f.status.clone(),
                status_label: device_status_label(&f.status)
                    .unwrap_or_default()
                    .to_owned(),
                error: f.error.clone(),
                cli_command: f.cli_command.clone(),
                code_input: f.code_input.clone(),
            },
            pool: self.pool.clone(),
            pool_loading: self.pool_loading,
            pool_adding: self.pool_adding,
            pool_error: self.pool_error.clone(),
            pool_added_seq: self.pool_added_seq,
            refresh_seq: self.refresh_seq,
            last_call: self.last_call.clone(),
        };
        let _ = self.snapshot_tx.send(snapshot);
    }

    async fn handle_op(&mut self, op: ProvidersOp) {
        match op {
            ProvidersOp::Activate { profile_id } => self.op_activate(profile_id).await,
            ProvidersOp::Refresh => self.op_refresh().await,
            ProvidersOp::StartFlow { provider_id } => self.op_start_flow(provider_id).await,
            ProvidersOp::SetCodeInput { code } => {
                self.flow.code_input = code;
                self.mark_dirty();
            }
            ProvidersOp::SubmitCode => self.op_submit_code().await,
            ProvidersOp::CancelFlow => self.op_cancel_flow().await,
            ProvidersOp::DismissFlow => {
                self.stop_polling();
                self.flow = FlowState::default();
                self.mark_dirty();
            }
            ProvidersOp::Disconnect { provider_id } => self.op_disconnect(provider_id).await,
            ProvidersOp::AddCredential {
                provider,
                api_key,
                label,
            } => self.op_add_credential(provider, api_key, label).await,
            ProvidersOp::RemoveCredential { provider, index } => {
                self.op_remove_credential(provider, index).await
            }
            ProvidersOp::ClearToast => {
                self.toast.clear();
                self.mark_dirty();
            }
            ProvidersOp::StartFixture => self.start_fixture(),
        }
    }

    // ── activation (config.rs op_activate, verbatim shape) ────────────────

    async fn op_activate(&mut self, profile_id: String) {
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
        // A profile switch drops any in-flight re-auth flow (mobile
        // clearScopeOwnedState parity) and the scope-owned lists.
        if self.rest.is_some() {
            self.stop_polling();
            self.flow = FlowState::default();
        }
        self.rest = Some(client);
        self.wired_profile_id = Some(profile.id);
        self.providers.clear();
        self.pool.clear();
        self.error = String::new();
        self.error_auth_stale = false;
        self.mark_dirty();
    }

    fn fail_activate(&mut self, reason: String) {
        self.error = reason;
        self.error_auth_stale = false;
        self.mark_dirty();
    }

    // ── catalog + pool loads ──────────────────────────────────────────────

    async fn op_refresh(&mut self) {
        if !self.has_client() {
            self.error = NO_CLIENT_MESSAGE.to_owned();
            self.mark_dirty();
            return;
        }
        self.loading = self.providers.is_empty();
        self.mark_dirty();
        self.load_providers().await;
        self.loading = false;
        self.load_pool().await;
        self.refresh_seq += 1;
        self.mark_dirty();
    }

    async fn load_providers(&mut self) {
        if self.fixture {
            self.error.clear();
            self.error_auth_stale = false;
            return;
        }
        match self.rest().get_oauth_providers().await {
            Ok(resp) => {
                self.providers = resp.providers;
                self.error.clear();
                self.error_auth_stale = false;
            }
            Err(e) => {
                let (message, stale) = describe(&e);
                self.error = format!("Failed to load providers: {message}");
                self.error_auth_stale = stale;
            }
        }
    }

    async fn load_pool(&mut self) {
        if self.fixture {
            self.pool_error.clear();
            return;
        }
        self.pool_loading = true;
        match self.rest().get_credential_pool().await {
            Ok(resp) => {
                self.pool = flatten_pool(&resp);
                self.pool_error.clear();
            }
            Err(e) => {
                self.pool_error = format!("Failed to load credentials: {}", describe(&e).0);
            }
        }
        self.pool_loading = false;
    }

    // ── re-auth flow ──────────────────────────────────────────────────────

    async fn op_start_flow(&mut self, provider_id: String) {
        if matches!(
            self.flow.phase,
            FlowPhase::Starting | FlowPhase::WaitingCode | FlowPhase::Polling
        ) {
            return;
        }
        let Some(provider) = self.providers.iter().find(|p| p.id == provider_id).cloned() else {
            self.flow = FlowState {
                phase: FlowPhase::Error,
                provider_id: provider_id.clone(),
                error: format!("Unknown provider: {provider_id}"),
                ..FlowState::default()
            };
            self.mark_dirty();
            return;
        };
        self.flow = FlowState {
            phase: FlowPhase::Starting,
            provider_id: provider.id.clone(),
            provider_name: provider.name.clone(),
            ..FlowState::default()
        };
        self.mark_dirty();

        // External providers never call /start — the backend 400s them and
        // the panel shows the CLI command (ProvidersViewModel.startOAuthFlow).
        if provider.flow_is_external() {
            self.flow.phase = FlowPhase::ShowCli;
            self.flow.cli_command = provider.cli_command.clone();
            self.mark_dirty();
            return;
        }

        self.record(call("POST", &start_path(&provider.id)));
        if self.fixture {
            self.fixture_poll_count = 0;
        }
        let result = if self.fixture {
            Ok(fixture_start(&provider))
        } else {
            self.rest().start_oauth_login(&provider.id).await
        };
        match result {
            Ok(start) => {
                let phase = phase_for_start(&start.flow);
                self.flow.session_id = start.session_id.clone();
                self.flow.expires_text = format_expiry(start.expires_in);
                self.flow.phase = phase;
                match phase {
                    FlowPhase::WaitingCode => {
                        let url = start.auth_url.clone().unwrap_or_default();
                        if is_safe_auth_url(&url) {
                            self.flow.auth_url = url;
                        } else {
                            self.flow.phase = FlowPhase::Error;
                            self.flow.error = "The server sent no usable sign-in link.".into();
                        }
                    }
                    FlowPhase::Polling => {
                        self.flow.user_code = start.user_code.clone().unwrap_or_default();
                        self.flow.verification_url =
                            start.verification_url.clone().unwrap_or_default();
                        self.arm_poll(poll_interval(start.poll_interval));
                    }
                    _ => {
                        self.flow.phase = FlowPhase::Error;
                        self.flow.error = format!("Unsupported OAuth flow: {}", start.flow);
                    }
                }
            }
            Err(e) => {
                self.flow.phase = FlowPhase::Error;
                self.flow.error = describe(&e).0;
            }
        }
        self.mark_dirty();
    }

    async fn poll_tick(&mut self) {
        self.stop_polling();
        if self.flow.phase != FlowPhase::Polling {
            return;
        }
        let provider_id = self.flow.provider_id.clone();
        let session_id = self.flow.session_id.clone();
        self.record(call("GET", &poll_path(&provider_id, &session_id)));
        let result = if self.fixture {
            Ok(self.fixture_poll())
        } else {
            self.rest()
                .poll_oauth_session(&provider_id, &session_id)
                .await
        };
        match result {
            Ok(poll) => {
                self.flow.status = poll.status.clone();
                match poll_step(&poll.status) {
                    PollStep::Approved => self.finish_flow().await,
                    PollStep::Failed => {
                        self.flow.phase = FlowPhase::Error;
                        self.flow.error = poll
                            .error_message
                            .filter(|m| !m.is_empty())
                            .unwrap_or_else(|| format!("OAuth flow ended ({})", poll.status));
                    }
                    PollStep::Continue => {
                        let every = self.poll_every;
                        self.arm_poll(every);
                    }
                }
            }
            Err(e) => match &e {
                // A hard 4xx (incl. 401) ends the flow; transient failures
                // never kill it (ProvidersViewModel.pollSession).
                RestError::Http {
                    code: 400..=499, ..
                }
                | RestError::AuthExpired { .. } => {
                    self.flow.phase = FlowPhase::Error;
                    self.flow.error = describe(&e).0;
                }
                _ => {
                    let every = self.poll_every;
                    self.arm_poll(every);
                }
            },
        }
        self.mark_dirty();
    }

    async fn op_submit_code(&mut self) {
        if self.flow.phase != FlowPhase::WaitingCode {
            return;
        }
        let code = self.flow.code_input.trim().to_owned();
        if code.is_empty() {
            self.flow.error = "Paste the authorization code first.".into();
            self.mark_dirty();
            return;
        }
        self.flow.status = "pending".into();
        self.flow.error.clear();
        self.mark_dirty();

        let provider_id = self.flow.provider_id.clone();
        let body = OAuthSubmitRequest {
            session_id: self.flow.session_id.clone(),
            code,
        };
        self.record(call("POST", &submit_path(&provider_id)));
        let result = if self.fixture {
            self.fixture_set_logged_in(&provider_id, true);
            Ok(OAuthSubmitResponse {
                ok: true,
                status: None,
                message: None,
            })
        } else {
            self.rest().submit_oauth_code(&provider_id, &body).await
        };
        match result {
            Ok(resp) if resp.ok => self.finish_flow().await,
            Ok(resp) => {
                self.flow.status = resp.status.unwrap_or_else(|| "error".to_owned());
                self.flow.error = resp
                    .message
                    .unwrap_or_else(|| "Submission rejected".to_owned());
            }
            Err(e) => {
                self.flow.status = "error".into();
                self.flow.error = describe(&e).0;
            }
        }
        self.mark_dirty();
    }

    /// Terminal success: stop polling, show DONE, reload the catalog. The
    /// DONE state is published before the reload so the dialog confirms it.
    async fn finish_flow(&mut self) {
        self.stop_polling();
        self.flow.phase = FlowPhase::Done;
        self.flow.status = "approved".into();
        self.flow.error.clear();
        self.toast = "OAuth connected".into();
        self.mark_dirty();
        self.load_providers().await;
        self.mark_dirty();
    }

    async fn op_cancel_flow(&mut self) {
        let session_id = self.flow.session_id.clone();
        self.stop_polling();
        self.flow = FlowState::default();
        self.mark_dirty();
        if !session_id.is_empty() {
            self.record(call("DELETE", &session_cancel_path(&session_id)));
            if self.fixture {
                return;
            }
            // Fire-and-forget: the answer is ignored (mobile swallows it too).
            let _ = self.rest().cancel_oauth_session(&session_id).await;
        }
    }

    fn fixture_poll(&mut self) -> OAuthPollResponse {
        self.fixture_poll_count += 1;
        let status = if self.fixture_poll_count >= 2 {
            "approved"
        } else {
            "pending"
        };
        OAuthPollResponse {
            session_id: FIXTURE_SESSION.to_owned(),
            status: status.to_owned(),
            error_message: None,
            expires_at: None,
        }
    }

    fn fixture_set_logged_in(&mut self, provider_id: &str, logged_in: bool) {
        if let Some(p) = self.providers.iter_mut().find(|p| p.id == provider_id) {
            p.status.logged_in = logged_in;
        }
    }

    // ── disconnect + pool ─────────────────────────────────────────────────

    async fn op_disconnect(&mut self, provider_id: String) {
        self.acting_id = provider_id.clone();
        self.mark_dirty();
        self.record(call("DELETE", &provider_path(&provider_id)));
        let result = if self.fixture {
            self.fixture_set_logged_in(&provider_id, false);
            Ok(())
        } else {
            self.rest().disconnect_oauth_provider(&provider_id).await
        };
        self.acting_id.clear();
        match result {
            Ok(()) => {
                self.toast = "Disconnected".into();
                self.load_providers().await;
                self.refresh_seq += 1;
            }
            Err(e) => {
                self.toast = format!("Disconnect failed: {}", describe(&e).0);
            }
        }
        self.mark_dirty();
    }

    async fn op_add_credential(&mut self, provider: String, api_key: String, label: String) {
        let request = match pool_add_request(&provider, &api_key, &label) {
            Ok(request) => request,
            Err(message) => {
                self.toast = message;
                self.mark_dirty();
                return;
            }
        };
        self.pool_adding = true;
        self.mark_dirty();
        self.record(call("POST", POOL_PATH));
        let result = if self.fixture {
            let index = self
                .pool
                .iter()
                .filter(|r| r.provider == request.provider)
                .map(|r| r.index)
                .max()
                .map_or(0, |m| m + 1);
            let label = request
                .label
                .clone()
                .unwrap_or_else(|| format!("(API key {index})"));
            self.pool.push(PoolRow {
                provider: request.provider.clone(),
                index,
                removable: true,
                label,
                token_preview: token_preview(&request.api_key),
                auth_type: "api_key".to_owned(),
                last_status: String::new(),
            });
            Ok(())
        } else {
            self.rest()
                .add_credential_pool_entry(request)
                .await
                .map(|_| ())
        };
        self.pool_adding = false;
        match result {
            Ok(()) => {
                self.toast = "Credential added".into();
                self.pool_added_seq += 1;
                self.load_pool().await;
            }
            Err(e) => {
                self.toast = format!("Failed to add credential: {}", describe(&e).0);
            }
        }
        self.mark_dirty();
    }

    async fn op_remove_credential(&mut self, provider: String, index: i64) {
        if index < 0 {
            self.toast = "This credential cannot be removed.".into();
            self.mark_dirty();
            return;
        }
        self.record(call("DELETE", &pool_entry_path(&provider, index)));
        let result = if self.fixture {
            self.pool
                .retain(|r| !(r.provider == provider && r.index == index));
            Ok(())
        } else {
            self.rest()
                .remove_credential_pool_entry(&provider, index)
                .await
                .map(|_| ())
        };
        match result {
            Ok(()) => {
                self.toast = "Credential removed".into();
                self.load_pool().await;
            }
            Err(e) => {
                self.toast = format!("Failed to remove credential: {}", describe(&e).0);
            }
        }
        self.mark_dirty();
    }

    // ── fixture (--settingssmoke: canned, no sockets, no stores) ──────────

    fn start_fixture(&mut self) {
        self.fixture = true;
        self.profiles = None;
        self.rest = None;
        self.wired_profile_id = None;
        self.providers = fixture_providers();
        self.pool = fixture_pool();
        self.stop_polling();
        self.flow = FlowState::default();
        self.fixture_poll_count = 0;
        self.loading = false;
        self.error.clear();
        self.error_auth_stale = false;
        self.acting_id.clear();
        self.toast.clear();
        self.pool_loading = false;
        self.pool_adding = false;
        self.pool_error.clear();
        self.pool_added_seq = 0;
        self.refresh_seq = 0;
        self.last_call.clear();
        self.mark_dirty();
    }
}

/// Sleep to a deadline, or never resolve when no poll is armed.
async fn sleep_until_opt(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending::<()>().await,
    }
}

fn fixture_start(provider: &OAuthProvider) -> OAuthStartResponse {
    match provider.flow.as_str() {
        "pkce" => OAuthStartResponse {
            session_id: FIXTURE_SESSION.to_owned(),
            flow: "pkce".to_owned(),
            auth_url: Some("https://example.invalid/oauth/authorize?fixture=1".to_owned()),
            expires_in: Some(600),
            ..OAuthStartResponse::default()
        },
        _ => OAuthStartResponse {
            session_id: FIXTURE_SESSION.to_owned(),
            flow: "device_code".to_owned(),
            user_code: Some("ABCD-1234".to_owned()),
            verification_url: Some("https://example.invalid/device".to_owned()),
            expires_in: Some(900),
            poll_interval: Some(1),
            ..OAuthStartResponse::default()
        },
    }
}

/// The canned provider catalog: one row per interesting branch
/// (pkce connect, device connect, connected+disconnectable, connected+hint,
/// external CLI).
pub fn fixture_providers() -> Vec<OAuthProvider> {
    vec![
        OAuthProvider {
            id: "anthropic".into(),
            name: "Anthropic".into(),
            flow: "pkce".into(),
            cli_command: "hermes auth anthropic".into(),
            disconnectable: true,
            ..OAuthProvider::default()
        },
        OAuthProvider {
            id: "openai-codex".into(),
            name: "OpenAI Codex".into(),
            flow: "device_code".into(),
            cli_command: "hermes auth openai-codex".into(),
            disconnectable: true,
            ..OAuthProvider::default()
        },
        OAuthProvider {
            id: "nous".into(),
            name: "Nous Portal".into(),
            flow: "device_code".into(),
            cli_command: "hermes auth nous".into(),
            disconnectable: true,
            status: OAuthProviderStatus {
                logged_in: true,
                source: Some("hermes".into()),
                source_label: Some("Hermes login".into()),
                token_preview: Some("…f00d".into()),
                expires_at: Some(LenientPrimitive("2026-12-01T00:00:00Z".into())),
                ..OAuthProviderStatus::default()
            },
            ..OAuthProvider::default()
        },
        OAuthProvider {
            id: "gemini-cli".into(),
            name: "Gemini CLI".into(),
            flow: "pkce".into(),
            cli_command: "gemini auth login".into(),
            disconnectable: false,
            disconnect_hint: Some("Managed by the gemini CLI on this host.".into()),
            disconnect_command: Some("gemini auth logout".into()),
            status: OAuthProviderStatus {
                logged_in: true,
                source_label: Some("gemini CLI".into()),
                ..OAuthProviderStatus::default()
            },
            ..OAuthProvider::default()
        },
        OAuthProvider {
            id: "claude-cli".into(),
            name: "Claude CLI".into(),
            flow: "external".into(),
            cli_command: "claude setup-token".into(),
            disconnectable: false,
            ..OAuthProvider::default()
        },
    ]
}

/// The canned credential pool: two openrouter entries (one labelled, one
/// unlabelled so the `(API key N)` fallback renders).
pub fn fixture_pool() -> Vec<PoolRow> {
    vec![
        PoolRow {
            provider: "openrouter".into(),
            index: 0,
            removable: true,
            label: "work".into(),
            token_preview: "…a1b2".into(),
            auth_type: "api_key".into(),
            last_status: "ok".into(),
        },
        PoolRow {
            provider: "openrouter".into(),
            index: 1,
            removable: true,
            label: "(API key 1)".into(),
            token_preview: "…9z9z".into(),
            auth_type: "api_key".into(),
            last_status: "error".into(),
        },
    ]
}

// ── Pure smoke table (settings_smoke.rs) ────────────────────────────────────

/// The Qt-free check for `--settingssmoke`: the pure contract the QML leg
/// drives through the real engine. Asserts exact REST paths/methods, the
/// poll terminal logic, the pool add wire key, and the secret-free preview.
pub fn smoke_check() -> Result<(), String> {
    let expect = |label: &str, got: String, want: &str| -> Result<(), String> {
        if got == want {
            Ok(())
        } else {
            Err(format!("{label}: got `{got}`, want `{want}`"))
        }
    };
    expect(
        "start call",
        call("POST", &start_path("nous")),
        "POST api/providers/oauth/nous/start",
    )?;
    expect(
        "submit call",
        call("POST", &submit_path("anthropic")),
        "POST api/providers/oauth/anthropic/submit",
    )?;
    expect(
        "poll call",
        call("GET", &poll_path("nous", "s1")),
        "GET api/providers/oauth/nous/poll/s1",
    )?;
    expect(
        "disconnect call",
        call("DELETE", &provider_path("nous")),
        "DELETE api/providers/oauth/nous",
    )?;
    expect(
        "cancel call",
        call("DELETE", &session_cancel_path("s1")),
        "DELETE api/providers/oauth/sessions/s1",
    )?;
    expect(
        "pool add call",
        call("POST", POOL_PATH),
        "POST api/credentials/pool",
    )?;
    expect(
        "pool remove call",
        call("DELETE", &pool_entry_path("openrouter", 1)),
        "DELETE api/credentials/pool/openrouter/1",
    )?;

    // The poll loop terminates on approved and failure, continues on pending.
    if poll_step("approved") != PollStep::Approved
        || poll_step("denied") != PollStep::Failed
        || poll_step("pending") != PollStep::Continue
    {
        return Err("poll terminal logic regressed".to_owned());
    }

    // The pool add body carries the `api_key` wire name, never `apiKey`.
    let body = serde_json::to_value(pool_add_request("openrouter", "sk-x-1234", "")?)
        .map_err(|e| format!("pool add body: {e}"))?;
    if body.get("api_key").is_none() || body.get("apiKey").is_some() {
        return Err(format!("pool add body wire name regressed: {body}"));
    }
    if body.get("label").is_some() {
        return Err("a blank label must be omitted from the add body".to_owned());
    }

    // The preview is masked; the fixture catalog's external row shows no action.
    if token_preview("sk-x-1234") != "…1234" {
        return Err("token preview must be …last4".to_owned());
    }
    let catalog = fixture_providers();
    if row_action(&catalog[4], false) != "how_to_connect" {
        return Err("external provider must show how-to-connect".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoke_table_is_green() {
        smoke_check().expect("providers smoke table");
    }

    #[test]
    fn poll_terminal_logic_matches_mobile() {
        assert_eq!(poll_step("approved"), PollStep::Approved);
        assert_eq!(poll_step("denied"), PollStep::Failed);
        assert_eq!(poll_step("expired"), PollStep::Failed);
        assert_eq!(poll_step("error"), PollStep::Failed);
        assert_eq!(poll_step("pending"), PollStep::Continue);
        assert_eq!(poll_step(""), PollStep::Continue);
    }

    #[test]
    fn poll_interval_defaults_and_floors() {
        assert_eq!(poll_interval(None), Duration::from_secs(5));
        assert_eq!(poll_interval(Some(0)), Duration::from_secs(1));
        assert_eq!(poll_interval(Some(-3)), Duration::from_secs(1));
        assert_eq!(poll_interval(Some(2)), Duration::from_secs(2));
    }

    #[test]
    fn flow_phase_follows_the_start_shape() {
        assert_eq!(phase_for_start("pkce"), FlowPhase::WaitingCode);
        assert_eq!(phase_for_start("device_code"), FlowPhase::Polling);
        assert_eq!(phase_for_start("external"), FlowPhase::Idle);
        assert!(!flow_is_active(FlowPhase::Idle));
        assert!(!flow_is_active(FlowPhase::Done));
        assert!(flow_is_active(FlowPhase::ShowCli));
        assert!(flow_is_active(FlowPhase::Polling));
    }

    #[test]
    fn auth_url_must_be_plain_http_or_https() {
        assert!(is_safe_auth_url("https://claude.ai/oauth/authorize?x=1"));
        assert!(is_safe_auth_url("HTTP://localhost:8080/cb"));
        assert!(!is_safe_auth_url("file:///etc/passwd"));
        assert!(!is_safe_auth_url("javascript:alert(1)"));
        assert!(!is_safe_auth_url("https://"));
        assert!(!is_safe_auth_url("https://a.example/ x"));
        assert!(!is_safe_auth_url(""));
    }

    #[test]
    fn expiry_and_device_labels() {
        assert_eq!(format_expiry(Some(900)), "15 min 0s");
        assert_eq!(format_expiry(Some(42)), "42s");
        assert_eq!(format_expiry(None), "");
        assert_eq!(
            device_status_label("pending"),
            Some("Waiting for authorization…")
        );
        assert_eq!(device_status_label("weird"), None);
    }

    #[test]
    fn row_actions_follow_mobile_order() {
        let catalog = fixture_providers();
        let by_id = |id: &str| catalog.iter().find(|p| p.id == id).unwrap();
        assert_eq!(row_action(by_id("anthropic"), false), "connect");
        assert_eq!(row_action(by_id("nous"), false), "disconnect");
        assert_eq!(row_action(by_id("gemini-cli"), false), "hint");
        assert_eq!(row_action(by_id("claude-cli"), false), "how_to_connect");
        // Any active flow disables every row, even a connected one.
        assert_eq!(row_action(by_id("nous"), true), "in_progress");
        assert_eq!(
            provider_status_label(by_id("claude-cli")),
            "External — connect via CLI"
        );
        assert_eq!(provider_status_label(by_id("nous")), "Connected");
    }

    #[test]
    fn hint_text_appends_the_command_when_present() {
        let catalog = fixture_providers();
        let gemini = catalog.iter().find(|p| p.id == "gemini-cli").unwrap();
        assert_eq!(
            hint_text(gemini),
            "Managed by the gemini CLI on this host.\nRun: gemini auth logout"
        );
        let anthropic = catalog.iter().find(|p| p.id == "anthropic").unwrap();
        assert_eq!(hint_text(anthropic), "");
    }

    #[test]
    fn pool_flattening_keeps_fallback_labels_and_marks_unindexed_entries() {
        let resp: CredentialPoolResponse = serde_json::from_value(serde_json::json!({
            "providers": [{
                "provider": "openrouter",
                "entries": [
                    {"index": 0, "label": "work", "token_preview": "…a1b2", "auth_type": "api_key", "last_status": "ok"},
                    {"index": 1, "token_preview": "…9z9z"},
                    {"token_preview": "…0000"}
                ]
            }]
        }))
        .unwrap();
        let rows = flatten_pool(&resp);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].label, "work");
        assert!(rows[0].removable);
        assert_eq!(rows[1].label, "(API key 1)");
        assert!(rows[1].removable);
        assert!(
            !rows[2].removable,
            "an unindexed entry must not be removable"
        );
        assert_eq!(rows[2].label, "(API key 0)");
        assert!(flatten_pool(&CredentialPoolResponse::default()).is_empty());
    }

    #[test]
    fn pool_add_validates_and_trims() {
        assert_eq!(
            pool_add_request("", "k", "").unwrap_err(),
            "Provider is required."
        );
        assert_eq!(
            pool_add_request("openrouter", "   ", "x").unwrap_err(),
            "Key/token is required"
        );
        let req = pool_add_request(" openrouter ", " sk-1234\n", "  ").unwrap();
        assert_eq!(req.provider, "openrouter");
        assert_eq!(req.api_key, "sk-1234");
        assert_eq!(req.label, None);
        let named = pool_add_request("openrouter", "sk-1", "work").unwrap();
        assert_eq!(named.label.as_deref(), Some("work"));
    }

    #[test]
    fn preview_never_contains_the_full_key() {
        let key = "sk-or-v1-supersecretvalue-5678";
        let preview = token_preview(key);
        assert_eq!(preview, "…5678");
        assert!(!preview.contains("supersecret"));
        assert_eq!(token_preview("ab"), "…ab");
    }

    #[test]
    fn wire_paths_match_the_proto_layout() {
        assert_eq!(provider_path("nous"), "api/providers/oauth/nous");
        assert_eq!(start_path("nous"), "api/providers/oauth/nous/start");
        assert_eq!(poll_path("nous", "s9"), "api/providers/oauth/nous/poll/s9");
        assert_eq!(session_cancel_path("s9"), "api/providers/oauth/sessions/s9");
        assert_eq!(
            pool_entry_path("openrouter", 0),
            "api/credentials/pool/openrouter/0"
        );
    }

    #[test]
    fn describe_maps_auth_expiry_to_the_shared_copy() {
        let (msg, stale) = describe(&RestError::AuthExpired {
            message: "x".into(),
        });
        assert_eq!(msg, AUTH_STALE_MESSAGE);
        assert!(stale);
        let (msg, stale) = describe(&RestError::Http {
            code: 400,
            message: "bad session".into(),
        });
        assert_eq!(msg, "bad session");
        assert!(!stale);
    }
}
