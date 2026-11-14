//! Rust-side connect engine (card T7): probe → auth-mode detection →
//! save/profile → connected, mirroring mobile `AuthLoginViewModel.kt`
//! (probeDashboardInternal / connect / connectTokenOnly / connectBasicAuth —
//! traced facts in docs/protocol-notes.md "Gateway REST API + auth").
//!
//! Ownership model (AGENTS.md): QML stays dumb; this engine owns ALL logic.
//! Engine ops run on a private tokio runtime (PLAN.md process model: the UI
//! never touches the network); results are queued as [`EngineEvent`]s and the
//! qobject pumps them onto Qt properties from the GUI thread. The engine
//! never touches Qt objects directly, so `--selftest` stays hermetic (inert
//! mode: no spawned work, no config-dir side effects).
//!
//! Error copy follows mobile strings: unreachable probe →
//! "Dashboard unreachable — check IP and port"; stale token (typed 401 from
//! card T4) → "Authentication token has expired. Please log in again.";
//! field validation uses mobile's own copy ("Session token is required"...).
//! Default-credential wording (README: admin/hermes) is deliberately NOT
//! surfaced — mobile keeps it out of the login UI too (decision recorded in
//! docs/protocol-notes.md § Connect screen).
//!
//! Desktop deltas vs mobile (recorded in protocol-notes.md): both auth modes
//! must pass a `GET api/sessions` check before the UI enters the connected
//! state (mobile only validates api/sessions in token mode); username/password
//! are never persisted (only the derived token / session cookie).

use hermes_proto::rest::{AuthMode, Gate, RestClient, RestError, ServerEndpoint};
use hermes_store::{ConnectionProfile, ProfileAuthMode, ProfileSecrets, ProfileStore, Profiles};
use serde_json::Value;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use tokio::runtime::Runtime;

/// Copy for a stale saved credential (card T4's typed 401 message).
pub const AUTH_STALE_MESSAGE: &str = "Authentication token has expired. Please log in again.";
/// Mobile `auth_login_error_unreachable`.
const UNREACHABLE_MESSAGE: &str = "Dashboard unreachable — check IP and port";

/// Install the process-wide session-rotation hook (once, at startup): when
/// the dashboard rotates a gated profile's `hermes_session_at` cookie, the new
/// value is written back to the saved profile so the next launch replays it.
pub fn install_session_rotation_hook() {
    hermes_proto::rest::set_session_rotation_hook(persist_rotated_cookie);
}

fn persist_rotated_cookie(base_url: &str, cookie: &str) {
    let result = ProfileStore::open_default()
        .and_then(|store| store.update_session_cookie(base_url, cookie));
    // Never print the cookie value; the error text carries no secrets.
    if let Err(err) = result {
        eprintln!("rotated session cookie not saved: {err}");
    }
}

/// GUI-facing view of one saved connection profile (mobile
/// "Enter as %1" list entries).
#[derive(Debug, Clone)]
pub struct ProfileView {
    pub id: String,
    pub name: String,
    pub base_url: String,
    /// Display label: `"token"` or `"basic-auth"` (card wording; the wire
    /// wsAuthParam stays inside hermes-store).
    pub auth_label: &'static str,
}

/// GUI-facing error carrying the stale-token flag so the re-auth affordance
/// can be offered specifically for that case (card T4's typed `AuthExpired`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiError {
    pub message: String,
    pub auth_stale: bool,
}

impl UiError {
    fn plain(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            auth_stale: false,
        }
    }

    fn stale() -> Self {
        Self {
            message: AUTH_STALE_MESSAGE.to_owned(),
            auth_stale: true,
        }
    }
}

/// One sign-in option as probed from the dashboard (mobile
/// `AuthProviderOption`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderView {
    /// Provider name sent in the login body (mobile AuthPayloads).
    pub name: String,
    /// Human list label (mobile display_name parity).
    pub display: String,
    pub supports_password: bool,
}

/// What the probe concluded (mobile `ProbeResult` → UI state).
#[derive(Debug, Clone)]
pub struct ProbePayload {
    /// `"open"` (auth gate down) or `"gated"`.
    pub gate_label: &'static str,
    /// Pre-selected mode: `"token"` (token-only), `"basic"` (password form)
    /// or `"browser"` (provider flow not ported to desktop).
    pub auth_mode: &'static str,
    pub providers: Vec<ProviderView>,
    /// Name of the pre-selected provider (mobile: first provider).
    pub selected_provider: Option<String>,
    /// SPA-embedded token to auto-fill in token mode (mobile TOKEN_ONLY
    /// auto-populate parity).
    pub suggested_token: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ProfilesPayload {
    pub profiles: Vec<ProfileView>,
    pub selected_id: Option<String>,
}

#[derive(Debug)]
pub enum EventKind {
    /// Saved-profile list changed (also after connect/refresh/remove).
    Profiles,
    /// Profile store open/read failed (list view shows an error + retry).
    Store,
    /// Probe finished.
    Probe,
    /// Connect attempt finished (form → connected state transition or error).
    Connect,
    /// Explicit stale-token re-extract + reconnect finished.
    Refresh,
    /// Profile removed (id in `removed_id`).
    Removed,
}

#[derive(Debug)]
pub struct EngineEvent {
    pub kind: EventKind,
    pub ok: bool,
    pub error: Option<UiError>,
    /// `Profiles`/`Store` payloads; `profiles` also rides alongside successful
    /// Connect/Refresh/Remove events (the list changed with them).
    pub profiles: Option<ProfilesPayload>,
    pub probe: Option<ProbePayload>,
    /// Connected profile on Connect/Refresh success.
    pub profile: Option<ProfileView>,
    /// Removed connection-profile id on `Removed`.
    pub removed_id: Option<String>,
    /// Saved profile a failed `Connect`/`Refresh` targeted (the id the user
    /// clicked). Lets the stale-token Refresh act on that profile instead of
    /// the store's selected one. `None` for new-connection attempts.
    pub target_id: Option<String>,
}

impl EngineEvent {
    fn fail(kind: EventKind, error: UiError) -> Self {
        Self {
            kind,
            ok: false,
            error: Some(error),
            profiles: None,
            probe: None,
            profile: None,
            removed_id: None,
            target_id: None,
        }
    }

    fn ok(kind: EventKind) -> Self {
        Self {
            kind,
            ok: true,
            error: None,
            profiles: None,
            probe: None,
            profile: None,
            removed_id: None,
            target_id: None,
        }
    }
}

/// Per-connection decision state from the last probe (mobile
/// `AuthLoginState` subset).
#[derive(Debug, Clone)]
struct ProbeState {
    /// Canonical (trailing-slashed) base URL the probe succeeded against.
    /// Connects always target THIS url; an edited QML field forces a re-probe
    /// via `reset_probe` (mobile baseUrl-derivation parity, issue #647 class).
    base_url: String,
    gating: bool,
    providers: Vec<ProviderView>,
    suggested_token: Option<String>,
}

struct EngineState {
    /// `None` = the store could not be opened (`store_error` carries why);
    /// profile ops then fail with the same reason until a reload succeeds.
    store: Option<ProfileStore>,
    store_error: Option<String>,
    probe: Option<ProbeState>,
    /// Profile-store dir override (tests). `None` = the XDG-managed default.
    profiles_dir: Option<std::path::PathBuf>,
}

/// Handle the qobject owns; methods enqueue ops, results arrive as events.
pub struct ConnectEngine {
    rt: Runtime,
    tx: Sender<EngineEvent>,
    rx: Arc<Mutex<Receiver<EngineEvent>>>,
    state: Arc<Mutex<EngineState>>,
    /// `--selftest` smoke: never spawn work (hermetic — no config side effects).
    inert: bool,
}

impl ConnectEngine {
    /// Engine on the default profile store. Publishes the saved list right
    /// away: nothing else triggers the first load on a fresh launch, and the
    /// Connect screen stays on its loading state until a `Profiles` event
    /// arrives (E4.7 follow-up: "Loading saved connections…" forever).
    pub fn new() -> Self {
        Self::build(None)
    }

    /// Engine rooted at an explicit profile-store dir (tests; same override
    /// pattern as `logs.rs` / `sessions.rs`).
    #[cfg(test)]
    pub fn with_profiles_dir(dir: std::path::PathBuf) -> Self {
        Self::build(Some(dir))
    }

    fn build(profiles_dir: Option<std::path::PathBuf>) -> Self {
        let (tx, rx) = mpsc::channel();
        let inert = std::env::args().any(|arg| arg == "--selftest");
        let engine = Self {
            rt: Runtime::new().expect("tokio runtime for the connect engine"),
            tx,
            rx: Arc::new(Mutex::new(rx)),
            state: Arc::new(Mutex::new(EngineState {
                store: None,
                store_error: None,
                probe: None,
                profiles_dir,
            })),
            inert,
        };
        engine.reload();
        engine
    }

    /// Drained by the qobject pump on the GUI thread.
    pub fn receiver(&self) -> Arc<Mutex<Receiver<EngineEvent>>> {
        Arc::clone(&self.rx)
    }

    fn spawn<F, Fut>(&self, op: F)
    where
        F: FnOnce(Arc<Mutex<EngineState>>, Sender<EngineEvent>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send,
    {
        if self.inert {
            return;
        }
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        self.rt.spawn(async move { op(state, tx).await });
    }

    /// Open the profile store (if needed) and publish the saved list.
    pub fn reload(&self) {
        self.spawn(|state, tx| async move {
            match ensure_store(&state).await {
                Ok(store) => send(&tx, profiles_event(&store)),
                Err(message) => send(
                    &tx,
                    EngineEvent::fail(EventKind::Store, UiError::plain(message)),
                ),
            }
        });
    }

    /// Probe `raw_url`: `GET api/status` → gate → SPA token / providers
    /// (credential-free, mobile `probeDashboardInternal` parity).
    pub fn probe(&self, raw_url: &str) {
        let raw_url = raw_url.to_owned();
        self.spawn(move |state, tx| async move {
            match probe_url(&raw_url).await {
                Ok((payload, probe_state)) => {
                    state.lock().expect("engine state poisoned").probe = Some(probe_state);
                    let mut event = EngineEvent::ok(EventKind::Probe);
                    event.probe = Some(payload);
                    send(&tx, event);
                }
                Err(error) => send(&tx, EngineEvent::fail(EventKind::Probe, error)),
            }
        });
    }

    /// Connect using the last probe's canonical URL (mobile `connect`):
    /// token mode validates via `GET api/sessions`; gated mode logs in
    /// (capturing the session cookie); both are REST-verified before the
    /// profile (+secrets) is saved and selected.
    pub fn connect(&self, name: &str, token: &str, username: &str, password: &str, provider: &str) {
        let name = name.to_owned();
        let token = token.to_owned();
        let username = username.to_owned();
        let password = password.to_owned();
        let provider = provider.to_owned();
        self.spawn(move |state, tx| async move {
            let result = connect_flow(&state, name, token, username, password, provider).await;
            finish_connect(&tx, EventKind::Connect, None, result).await;
        });
    }

    /// Reconnect (restart parity) from a saved profile + its secrets.
    pub fn connect_saved(&self, id: &str) {
        let id = id.to_owned();
        self.spawn(move |state, tx| async move {
            let target = id.clone();
            let result = connect_saved_flow(&state, id).await;
            finish_connect(&tx, EventKind::Connect, Some(target), result).await;
        });
    }

    /// Explicit stale-token recovery for token-mode profiles (mobile
    /// `refreshIfStale` parity, caller-driven single-shot — card T4 exposed
    /// `refresh_spa_token` for exactly this): re-extract from the SPA,
    /// validate, persist, reconnect once. Never loops.
    pub fn refresh_saved(&self, id: &str) {
        let id = id.to_owned();
        self.spawn(move |state, tx| async move {
            let target = id.clone();
            let result = refresh_saved_flow(&state, id).await;
            finish_connect(&tx, EventKind::Refresh, Some(target), result).await;
        });
    }

    /// Delete a profile (and its secrets). Deleting the selected+connected
    /// profile drops the connected state (selection cleared in the store).
    pub fn remove_profile(&self, id: &str) {
        let id = id.to_owned();
        self.spawn(move |state, tx| async move {
            match ensure_store(&state).await {
                Ok(store) => {
                    // Deleting an unknown id is a no-op snapshot refresh —
                    // idempotent by design.
                    if let Err(e) = store.delete(&id) {
                        send(
                            &tx,
                            EngineEvent::fail(EventKind::Removed, UiError::plain(e.to_string())),
                        );
                        return;
                    }
                    let mut event = profiles_event(&store);
                    event.kind = EventKind::Removed;
                    event.removed_id = Some(id);
                    send(&tx, event);
                }
                Err(message) => send(
                    &tx,
                    EngineEvent::fail(EventKind::Removed, UiError::plain(message)),
                ),
            }
        });
    }
}

fn send(tx: &Sender<EngineEvent>, event: EngineEvent) {
    let _ = tx.send(event);
}

// ── store plumbing ───────────────────────────────────────────────────────

/// Open-or-return the cached profile store. File I/O is tiny TOML
/// read/write; it runs inline on background runtime threads, never the Qt
/// thread (the PLAN.md dedicated-thread rule targets the GUI's store access).
async fn ensure_store(state: &Arc<Mutex<EngineState>>) -> Result<ProfileStore, String> {
    let dir = {
        let st = state.lock().expect("engine state poisoned");
        if let Some(store) = &st.store {
            return Ok(store.clone());
        }
        st.profiles_dir.clone()
    };
    let opened = match &dir {
        Some(dir) => ProfileStore::open(dir),
        None => ProfileStore::open_default(),
    };
    match opened {
        Ok(store) => {
            let mut st = state.lock().expect("engine state poisoned");
            st.store = Some(store.clone());
            st.store_error = None;
            Ok(store)
        }
        Err(e) => {
            let message = e.to_string();
            state.lock().expect("engine state poisoned").store_error = Some(message.clone());
            Err(message)
        }
    }
}

fn profiles_event(store: &ProfileStore) -> EngineEvent {
    let snap: Profiles = store.snapshot();
    EngineEvent {
        kind: EventKind::Profiles,
        ok: true,
        error: None,
        profiles: Some(ProfilesPayload {
            profiles: snap.profiles.iter().map(profile_view).collect(),
            selected_id: snap.selected_id.clone(),
        }),
        probe: None,
        profile: None,
        removed_id: None,
        target_id: None,
    }
}

fn profile_view(p: &ConnectionProfile) -> ProfileView {
    ProfileView {
        id: p.id.clone(),
        name: p.name.clone(),
        base_url: p.base_url.clone(),
        auth_label: display_auth(p.auth_mode),
    }
}

fn display_auth(auth: ProfileAuthMode) -> &'static str {
    match auth {
        ProfileAuthMode::Token => "token",
        ProfileAuthMode::Ticket => "basic-auth",
    }
}

/// Persist a (possibly new) connection + secrets; reuse an existing profile
/// id when the same base URL is connected again, so the list never
/// duplicates a server.
async fn persist_connection(
    store: &ProfileStore,
    endpoint: &ServerEndpoint,
    name: &str,
    auth_mode: ProfileAuthMode,
    secrets: ProfileSecrets,
) -> Result<String, String> {
    let host = endpoint.host().to_owned();
    let port = endpoint.base_url().port_or_known_default().unwrap_or(80);
    let base_url = endpoint.to_string();
    let snap = store.snapshot();
    let existing = snap.by_base_url(&base_url).cloned();
    let id = existing
        .as_ref()
        .map(|p| p.id.clone())
        .unwrap_or_else(ProfileStore::new_id);
    let trimmed = name.trim();
    let profile = ConnectionProfile {
        id: id.clone(),
        name: if trimmed.is_empty() {
            existing
                .map(|p| p.name)
                .unwrap_or_else(|| format!("{host}:{port}"))
        } else {
            trimmed.to_owned()
        },
        host,
        port,
        base_url,
        auth_mode,
    };
    store
        .upsert(profile, Some(secrets))
        .map_err(|e| e.to_string())?;
    store.set_selected(Some(&id)).map_err(|e| e.to_string())?;
    Ok(id)
}

// ── probe ────────────────────────────────────────────────────────────────

enum ErrorCtx {
    /// Credential-free status probe.
    Probe,
    /// Gated password login (401 here = wrong credentials, not staleness).
    Login,
    /// Token validation / reconnect / refresh REST checks.
    Reconnect,
}

fn rest_error_to_ui(err: &RestError, ctx: ErrorCtx) -> UiError {
    match err {
        RestError::Connection { message } => match ctx {
            ErrorCtx::Probe => UiError {
                message: UNREACHABLE_MESSAGE.to_owned(),
                auth_stale: false,
            },
            _ => UiError::plain(format!("Connection failed: {message}")),
        },
        // Typed 401 from card T4: stale for an *established* credential;
        // in the login form it simply means wrong credentials.
        RestError::AuthExpired { .. } => match ctx {
            ErrorCtx::Login => UiError {
                message: "Sign-in failed: wrong username or password.".to_owned(),
                auth_stale: false,
            },
            _ => UiError::stale(),
        },
        other => UiError::plain(other.to_string()),
    }
}

/// Auth mode for a gate-down (loopback / `--insecure`) dashboard, mobile
/// a96f326e: the session token is the sign-in. An embedded SPA token
/// pre-fills the field; without one the user enters a token manually. The
/// old "all" placeholder (token + basic fields, connecting as basic) sent a
/// password login to an ungated dashboard that cannot accept it.
fn open_gate_auth_mode() -> &'static str {
    "token"
}

async fn probe_url(raw_url: &str) -> Result<(ProbePayload, ProbeState), UiError> {
    let endpoint = ServerEndpoint::parse(raw_url).map_err(|e| UiError::plain(e.to_string()))?;
    let client = RestClient::builder(endpoint.clone())
        .build()
        .map_err(|e| rest_error_to_ui(&e, ErrorCtx::Probe))?;
    let result = client
        .probe()
        .await
        .map_err(|e| rest_error_to_ui(&e, ErrorCtx::Probe))?;

    let (gating, providers, suggested_token, auth_mode) = match &result.gate {
        // Gate down: the token is the sign-in (mobile a96f326e). An embedded
        // SPA token pre-fills it; otherwise the user types one.
        Gate::Open { spa_token } => (false, Vec::new(), spa_token.clone(), open_gate_auth_mode()),
        Gate::Gated { providers } => {
            let list: Vec<ProviderView> = providers
                .iter()
                .map(|p| ProviderView {
                    name: p.name.clone(),
                    display: p.display_name.clone(),
                    supports_password: p.supports_password,
                })
                .collect();
            // Mobile deriveAuthMode: the FIRST provider decides the initial
            // mode; none → password form (login defaults provider `basic`).
            let mode = match list.first() {
                None => "basic",
                Some(first) if first.supports_password => "basic",
                Some(_) => "browser",
            };
            (true, list, None, mode)
        }
    };
    let selected_provider = providers.first().map(|p| p.name.clone());
    let state = ProbeState {
        base_url: endpoint.to_string(),
        gating,
        providers,
        suggested_token,
    };
    let payload = ProbePayload {
        gate_label: if gating { "gated" } else { "open" },
        auth_mode,
        providers: state.providers.clone(),
        selected_provider,
        suggested_token: state.suggested_token.clone(),
    };
    Ok((payload, state))
}

// ── connect flows ────────────────────────────────────────────────────────

async fn connect_flow(
    state: &Arc<Mutex<EngineState>>,
    name: String,
    token: String,
    username: String,
    password: String,
    provider: String,
) -> Result<(ProfileStore, ConnectionProfile), UiError> {
    let probe = state
        .lock()
        .expect("engine state poisoned")
        .probe
        .clone()
        .ok_or_else(|| UiError::plain("Probe the dashboard before connecting."))?;
    let endpoint =
        ServerEndpoint::parse(&probe.base_url).map_err(|e| UiError::plain(e.to_string()))?;

    enum Flow {
        Token,
        Basic { provider_name: Option<String> },
    }

    // Mobile onProviderSelected parity: the chosen (or pre-selected)
    // provider decides the mode at connect time, not the probe-time default.
    fn basic_flow(providers: &[ProviderView], provider: &str) -> Result<Flow, UiError> {
        let chosen = if provider.trim().is_empty() {
            providers.first().cloned()
        } else {
            providers
                .iter()
                .find(|p| p.name == provider.trim())
                .cloned()
        };
        match chosen {
            None => Ok(Flow::Basic {
                provider_name: None,
            }),
            Some(p) if p.supports_password => Ok(Flow::Basic {
                provider_name: Some(p.name),
            }),
            Some(_) => Err(UiError::plain(
                "Browser sign-in is not supported in the desktop app yet.",
            )),
        }
    }

    let flow = if probe.gating {
        basic_flow(&probe.providers, &provider)?
    } else if !token.trim().is_empty() {
        Flow::Token
    } else if !probe.gating && probe.suggested_token.is_none() {
        // Mobile ALL: gate-down dashboard, no embedded SPA token — the user
        // may still hold basic credentials (connectBasicAuth parity).
        basic_flow(&probe.providers, &provider)?
    } else {
        return Err(UiError::plain("Session token is required"));
    };

    let client = match flow {
        Flow::Token => {
            if token.trim().is_empty() {
                return Err(UiError::plain("Session token is required"));
            }
            RestClient::builder(endpoint.clone())
                .auth_mode(AuthMode::Token {
                    token: token.to_owned(),
                })
                .build()
                .map_err(|e| rest_error_to_ui(&e, ErrorCtx::Reconnect))?
        }
        Flow::Basic { .. } => {
            if username.trim().is_empty() {
                return Err(UiError::plain("Username is required"));
            }
            if password.is_empty() {
                return Err(UiError::plain("Password is required"));
            }
            RestClient::builder(endpoint.clone())
                .auth_mode(AuthMode::Basic {
                    username: username.to_owned(),
                    password: password.to_owned(),
                })
                .build()
                .map_err(|e| rest_error_to_ui(&e, ErrorCtx::Reconnect))?
        }
    };

    // Gated: login captures the session cookie into the client (card T4).
    if let Flow::Basic { provider_name } = &flow {
        client
            .login_basic(&username, &password, provider_name.as_deref())
            .await
            .map_err(|e| rest_error_to_ui(&e, ErrorCtx::Login))?;
    }

    // Uniform connected-state gate: the REST surface answers with the
    // credentials that will be persisted (mobile validates api/sessions in
    // token mode; desktop validates for BOTH modes before "connected").
    let _: Value = client
        .get_json("api/sessions")
        .await
        .map_err(|e| rest_error_to_ui(&e, ErrorCtx::Reconnect))?;

    let (auth_mode, secrets) = match flow {
        Flow::Token => (
            ProfileAuthMode::Token,
            // Token connects clear any stale session cookie (mobile
            // AuthManager.setSessionCookie(null) parity).
            ProfileSecrets::from_auth(ProfileAuthMode::Token, Some(token), None),
        ),
        Flow::Basic { .. } => (
            ProfileAuthMode::Ticket,
            ProfileSecrets::from_auth(ProfileAuthMode::Ticket, None, client.session_cookie()),
        ),
    };

    let store = ensure_store(state).await.map_err(UiError::plain)?;
    let id = persist_connection(&store, &endpoint, &name, auth_mode, secrets)
        .await
        .map_err(UiError::plain)?;
    let profile = store
        .snapshot()
        .by_id(&id)
        .cloned()
        .ok_or_else(|| UiError::plain("profile vanished after save"))?;
    Ok((store, profile))
}

/// Restart parity: rebuild the REST client FROM THE STORED credentials only
/// (token or session cookie — never the password, which is not persisted)
/// and verify the REST surface before entering the connected state.
async fn connect_saved_flow(
    state: &Arc<Mutex<EngineState>>,
    id: String,
) -> Result<(ProfileStore, ConnectionProfile), UiError> {
    let store = ensure_store(state).await.map_err(UiError::plain)?;
    let profile = store
        .snapshot()
        .by_id(&id)
        .cloned()
        .ok_or_else(|| UiError::plain(format!("unknown connection profile {id:?}")))?;
    let secrets = store.secrets_for(&id);

    let endpoint =
        ServerEndpoint::parse(&profile.base_url).map_err(|e| UiError::plain(e.to_string()))?;
    let client = match profile.auth_mode {
        ProfileAuthMode::Token => {
            let token = secrets
                .token
                .clone()
                .filter(|t| !t.trim().is_empty())
                .ok_or_else(UiError::stale)?;
            RestClient::builder(endpoint)
                .auth_mode(AuthMode::Token { token })
                .build()
                .map_err(|e| rest_error_to_ui(&e, ErrorCtx::Reconnect))?
        }
        ProfileAuthMode::Ticket => {
            let cookie = secrets.session_cookie.clone().ok_or_else(UiError::stale)?;
            let client = RestClient::builder(endpoint)
                .auth_mode(AuthMode::Basic {
                    username: String::new(),
                    password: String::new(),
                })
                .build()
                .map_err(|e| rest_error_to_ui(&e, ErrorCtx::Reconnect))?;
            client.set_session_cookie(Some(&cookie));
            client
        }
    };
    let _: Value = client
        .get_json("api/sessions")
        .await
        .map_err(|e| rest_error_to_ui(&e, ErrorCtx::Reconnect))?;

    store
        .set_selected(Some(&profile.id))
        .map_err(|e| UiError::plain(e.to_string()))?;
    Ok((store, profile))
}

/// Caller-driven single-shot stale-token recovery (mobile `refreshIfStale`
/// parity, no in-client retry): re-extract the SPA token, validate it, save
/// it, reconnect once.
async fn refresh_saved_flow(
    state: &Arc<Mutex<EngineState>>,
    id: String,
) -> Result<(ProfileStore, ConnectionProfile), UiError> {
    let store = ensure_store(state).await.map_err(UiError::plain)?;
    let profile = store
        .snapshot()
        .by_id(&id)
        .cloned()
        .ok_or_else(|| UiError::plain(format!("unknown connection profile {id:?}")))?;
    if profile.auth_mode != ProfileAuthMode::Token {
        return Err(UiError::plain(
            "Token refresh applies to token-mode connections; sign in again instead.",
        ));
    }

    let endpoint =
        ServerEndpoint::parse(&profile.base_url).map_err(|e| UiError::plain(e.to_string()))?;
    let extractor = RestClient::builder(endpoint.clone())
        .build()
        .map_err(|e| rest_error_to_ui(&e, ErrorCtx::Reconnect))?;
    let fresh = extractor.refresh_spa_token().await.map_err(|e| {
        let mut err = rest_error_to_ui(&e, ErrorCtx::Reconnect);
        err.message = format!("Token refresh failed: {}", err.message);
        err
    })?;

    let client = RestClient::builder(endpoint)
        .auth_mode(AuthMode::Token {
            token: fresh.clone(),
        })
        .build()
        .map_err(|e| rest_error_to_ui(&e, ErrorCtx::Reconnect))?;
    let _: Value = client
        .get_json("api/sessions")
        .await
        .map_err(|e| rest_error_to_ui(&e, ErrorCtx::Reconnect))?;

    let secrets = store
        .secrets_for(&profile.id)
        .merged_with(ProfileAuthMode::Token, Some(fresh));
    store
        .upsert(profile.clone(), Some(secrets))
        .map_err(|e| UiError::plain(e.to_string()))?;
    store
        .set_selected(Some(&profile.id))
        .map_err(|e| UiError::plain(e.to_string()))?;
    Ok((store, profile))
}

/// Publish the outcome: refreshed profile list + the op result carrying the
/// saved (re)connected profile. The list event goes first so the GUI ends
/// on the state transition (connected), not the list.
async fn finish_connect(
    tx: &Sender<EngineEvent>,
    kind: EventKind,
    target_id: Option<String>,
    result: Result<(ProfileStore, ConnectionProfile), UiError>,
) {
    match result {
        Ok((store, profile)) => {
            let view = profile_view(&profile);
            send(tx, profiles_event(&store));
            let mut done = EngineEvent::ok(kind);
            done.profile = Some(view);
            send(tx, done);
        }
        Err(error) => {
            let mut failed = EngineEvent::fail(kind, error);
            failed.target_id = target_id;
            send(tx, failed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn temp_profiles(tag: &str) -> std::path::PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "hermes-connect-test-{tag}-{seq}-{}",
            std::process::id()
        ));
        // The override dir pre-exists; the store contract expects that.
        std::fs::create_dir_all(&dir).expect("profiles dir");
        dir
    }

    fn seed(dir: &std::path::Path, id: &str, port: u16) {
        let store = ProfileStore::open(dir).expect("open seed profiles");
        store
            .upsert(
                ConnectionProfile {
                    id: id.to_owned(),
                    name: format!("127.0.0.1:{port}"),
                    host: "127.0.0.1".to_owned(),
                    port,
                    base_url: format!("http://127.0.0.1:{port}/"),
                    auth_mode: ProfileAuthMode::Token,
                },
                Some(ProfileSecrets {
                    token: Some("seed-token".to_owned()),
                    session_cookie: None,
                }),
            )
            .expect("seed profile");
    }

    /// Mobile a96f326e: a gate-down (loopback) dashboard without an embedded
    /// SPA token must offer token sign-in only, never the basic/password form.
    #[tokio::test]
    async fn gate_down_without_spa_token_offers_token_login_only() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/status"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(
                    serde_json::json!({ "auth_required": false, "version": "test" }),
                ),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/"))
            .respond_with(ResponseTemplate::new(200).set_body_string("<html>no token</html>"))
            .mount(&server)
            .await;

        let (payload, state) = probe_url(&server.uri()).await.expect("probe");
        assert_eq!(payload.gate_label, "open");
        assert_eq!(payload.auth_mode, "token");
        assert_eq!(payload.suggested_token, None);
        assert!(!state.gating);
    }

    /// E4.7 follow-up regression: with saved profiles on disk, a fresh engine
    /// publishes both without any caller invoking `reload()`. Before the fix
    /// nothing triggered the first load, so the Connect screen stayed on
    /// "Loading saved connections…" forever.
    #[test]
    fn fresh_engine_publishes_saved_profiles_without_a_caller() {
        let dir = temp_profiles("fresh-launch");
        seed(&dir, "p-one", 9219);
        seed(&dir, "p-two", 9220);

        let engine = ConnectEngine::with_profiles_dir(dir.clone());
        let rx = engine.receiver();
        let event = rx
            .lock()
            .expect("receiver")
            .recv_timeout(Duration::from_secs(5))
            .expect("Profiles event without an explicit reload");

        assert!(matches!(event.kind, EventKind::Profiles));
        let payload = event.profiles.expect("profiles payload");
        let ids: Vec<&str> = payload.profiles.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["p-one", "p-two"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Stale-token Refresh must target the profile whose connect FAILED, not
    /// the store's selected profile. The failing Connect event carries the
    /// clicked profile id so the Refresh button can use it.
    #[test]
    fn failed_connect_saved_reports_clicked_profile_not_selected() {
        let dir = temp_profiles("failed-target");
        // Dead ports: the connect fails at the transport layer.
        seed(&dir, "p-selected", 1);
        seed(&dir, "p-clicked", 2);
        ProfileStore::open(&dir)
            .expect("open store")
            .set_selected(Some("p-selected"))
            .expect("select");

        let engine = ConnectEngine::with_profiles_dir(dir.clone());
        let rx = engine.receiver();
        engine.connect_saved("p-clicked");

        let rx = rx.lock().expect("receiver");
        let failed = loop {
            let event = rx
                .recv_timeout(Duration::from_secs(10))
                .expect("connect failure event");
            if matches!(event.kind, EventKind::Connect) {
                break event;
            }
        };
        assert!(!failed.ok, "connect to a dead port must fail");
        assert_eq!(failed.target_id.as_deref(), Some("p-clicked"));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The store cached by the startup load is reused: an explicit reload
    /// after it still answers (no store-mutex deadlock, no stale list).
    #[test]
    fn reload_after_startup_still_answers() {
        let dir = temp_profiles("reload-after-start");
        seed(&dir, "p-only", 9219);

        let engine = ConnectEngine::with_profiles_dir(dir.clone());
        let rx = engine.receiver();
        let _startup = rx
            .lock()
            .expect("receiver")
            .recv_timeout(Duration::from_secs(5))
            .expect("startup Profiles event");

        engine.reload();
        let event = rx
            .lock()
            .expect("receiver")
            .recv_timeout(Duration::from_secs(5))
            .expect("second Profiles event");
        assert!(matches!(event.kind, EventKind::Profiles));
        assert_eq!(event.profiles.expect("payload").profiles.len(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }
}
