//! Rust-side connect engine (card T7): probe → auth-mode detection →
//! save/profile → connected, mirroring mobile `AuthLoginViewModel.kt`
//! (probeDashboardInternal / connect / connectTokenOnly / connectBasicAuth —
//! traced facts in docs/protocol-notes.md "Gateway REST API + auth").
//!
//! Ownership model (AGENTS.md): QML stays dumb; this engine owns ALL logic.
//! Engine ops run on a private tokio runtime (ARCHITECTURE.md process model: the UI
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
//! state (mobile only validates api/sessions in token mode). Gated profiles
//! keep the username in profiles.toml and the password in the OS keyring
//! (QoL t_c7c241a5), so an expired session renews silently; the password is
//! never written to a file or logged.

use hermes_proto::rest::{AuthMode, Gate, RestClient, RestError, ServerEndpoint};
use hermes_store::{
    ConnectionProfile, PasswordVault, ProfileAuthMode, ProfileSecrets, ProfileStore, Profiles,
    SecretServiceVault, guard_secret,
};
use serde_json::Value;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use tokio::runtime::Runtime;

/// Copy for a stale saved credential (card T4's typed 401 message).
pub const AUTH_STALE_MESSAGE: &str = "Authentication token has expired. Please log in again.";
/// Mobile `auth_login_error_unreachable`.
const UNREACHABLE_MESSAGE: &str = "Dashboard unreachable — check IP and port";
/// Shown after a connect whose password was not saved (newline guard).
const NEWLINE_PASSWORD_NOTICE: &str = "Your password contains a line break, so it was not saved in the system keyring. Sign-in will ask for it again when the session expires.";
/// Shown after a connect whose password was not saved (no keyring).
const KEYRING_UNAVAILABLE_NOTICE: &str = "The system keyring is unavailable, so the password was not saved. Sign-in will ask for it again when the session expires.";
/// Shown after a token-mode connect whose token was not saved (newline guard).
const NEWLINE_TOKEN_NOTICE: &str =
    "The session token contains a line break, so it was not saved. Sign in again when it expires.";
/// Prompt copy when a saved gated sign-in cannot be renewed silently.
const PROMPT_NO_STORED_MESSAGE: &str =
    "Your saved sign-in has expired. Enter your password to sign in again.";
/// Prompt copy when the stored password no longer works.
const PROMPT_REJECTED_MESSAGE: &str =
    "The saved password was rejected. Enter your password to sign in again.";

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
    /// The "Refresh session token" affordance applies (token mode only; the
    /// engine decides so QML never inspects the auth mode).
    pub token_refresh: bool,
}

/// Whether the stale-token "Refresh session token" action is offered for a
/// profile. Token mode only (QOL-PLAN Q24): ticket profiles re-authenticate
/// through the sign-in form, and `refresh_saved_flow` rejects them anyway.
pub fn token_refresh_offered(auth: ProfileAuthMode) -> bool {
    auth == ProfileAuthMode::Token
}

/// GUI-facing error carrying the stale-token flag so the re-auth affordance
/// can be offered specifically for that case (card T4's typed `AuthExpired`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiError {
    pub message: String,
    pub auth_stale: bool,
    /// The saved gated sign-in cannot be renewed without the password: the
    /// form asks for it (username prefilled). Never set for token profiles.
    pub needs_password: bool,
}

impl UiError {
    fn plain(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            auth_stale: false,
            needs_password: false,
        }
    }

    fn stale() -> Self {
        Self {
            message: AUTH_STALE_MESSAGE.to_owned(),
            auth_stale: true,
            needs_password: false,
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
    /// Login username of the saved profile being re-authenticated; prefills
    /// the sign-in form (None for a plain probe).
    pub username: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ProfilesPayload {
    pub profiles: Vec<ProfileView>,
    pub selected_id: Option<String>,
    /// Default connection (auto-connected on launch); `None` = no default.
    pub default_id: Option<String>,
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
    /// Default connection set or cleared (`profiles` carries the new list);
    /// `ok = false` means the change was refused (`error`).
    Default,
    /// Launch auto-connect started for the default profile (`target_id`).
    Launching,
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
    /// Notice after a successful connect (why a password or token was not saved).
    pub notice: Option<String>,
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
            notice: None,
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
            notice: None,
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
    /// Password vault for gated profiles (Secret Service in the app, a fake in tests).
    vault: Arc<dyn PasswordVault>,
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
        Self::build(None, Arc::new(SecretServiceVault))
    }

    /// Engine rooted at an explicit profile-store dir (tests; same override
    /// pattern as `logs.rs` / `sessions.rs`).
    #[cfg(test)]
    pub fn with_profiles_dir(dir: std::path::PathBuf) -> Self {
        Self::build(Some(dir), Arc::new(SecretServiceVault))
    }

    fn build(profiles_dir: Option<std::path::PathBuf>, vault: Arc<dyn PasswordVault>) -> Self {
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
                vault,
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
            if matches!(&result, Err(error) if error.needs_password) {
                prepare_password_prompt(&state, &tx, &target).await;
            }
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

    /// Set (`Some`) or clear (`None`) the default connection. The default is
    /// connected automatically on launch; it is independent of the
    /// last-used selection.
    pub fn set_default(&self, id: Option<&str>) {
        let id = id.map(ToOwned::to_owned);
        self.spawn(move |state, tx| async move {
            let result = match ensure_store(&state).await {
                Ok(store) => store
                    .set_default(id.as_deref())
                    .map(|()| store)
                    .map_err(|e| UiError::plain(e.to_string())),
                Err(message) => Err(UiError::plain(message)),
            };
            match result {
                Ok(store) => {
                    let mut event = profiles_event(&store);
                    event.kind = EventKind::Default;
                    send(&tx, event);
                }
                Err(error) => send(&tx, EngineEvent::fail(EventKind::Default, error)),
            }
        });
    }

    /// Launch auto-connect: when a default profile is set, connect to it once
    /// through the saved-connection path ("Enter as"). A failed attempt is a
    /// Connect failure, so the connect screen shows its message; nothing
    /// retries. Returns whether a launch was started, so the GUI can show the
    /// busy state at once.
    pub fn launch_default(&self) -> bool {
        if self.inert {
            return false;
        }
        let Some(id) = default_id_from_disk(&self.state) else {
            return false;
        };
        self.spawn(move |state, tx| async move {
            let Ok(store) = ensure_store(&state).await else {
                return;
            };
            // Re-check: the default may have been cleared since the peek.
            if store.snapshot().default_id.as_deref() != Some(id.as_str()) {
                return;
            }
            let mut launching = EngineEvent::ok(EventKind::Launching);
            launching.target_id = Some(id.clone());
            send(&tx, launching);
            let target = id.clone();
            let result = connect_saved_flow(&state, id).await;
            if matches!(&result, Err(error) if error.needs_password) {
                prepare_password_prompt(&state, &tx, &target).await;
            }
            finish_connect(&tx, EventKind::Connect, Some(target), result).await;
        });
        true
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
/// thread (the ARCHITECTURE.md dedicated-thread rule targets the GUI's store access).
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

/// Default profile id, read synchronously from the store on the caller's
/// thread (a small TOML read at startup). `None` when there is no default or
/// the store cannot be read; that error is reported by the normal reload.
fn default_id_from_disk(state: &Arc<Mutex<EngineState>>) -> Option<String> {
    let cached = state.lock().expect("engine state poisoned").store.clone();
    let store = match cached {
        Some(store) => store,
        None => {
            let dir = state
                .lock()
                .expect("engine state poisoned")
                .profiles_dir
                .clone();
            match dir {
                Some(dir) => ProfileStore::open(&dir).ok()?,
                None => ProfileStore::open_default().ok()?,
            }
        }
    };
    store.snapshot().default_id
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
            default_id: snap.default_id.clone(),
        }),
        probe: None,
        profile: None,
        removed_id: None,
        target_id: None,
        notice: None,
    }
}

fn profile_view(p: &ConnectionProfile) -> ProfileView {
    ProfileView {
        id: p.id.clone(),
        name: p.name.clone(),
        base_url: p.base_url.clone(),
        auth_label: display_auth(p.auth_mode),
        token_refresh: token_refresh_offered(p.auth_mode),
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
    username: Option<String>,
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
        username,
        reprompt_on_expiry: false,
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
                needs_password: false,
            },
            _ => UiError::plain(format!("Connection failed: {message}")),
        },
        // Typed 401 from card T4: stale for an *established* credential;
        // in the login form it simply means wrong credentials.
        RestError::AuthExpired { .. } => match ctx {
            ErrorCtx::Login => UiError {
                message: "Sign-in failed: wrong username or password.".to_owned(),
                auth_stale: false,
                needs_password: false,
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
        username: None,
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
) -> Result<(ProfileStore, ConnectionProfile, Option<String>), UiError> {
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

    // Newline guard (owner decision, QoL t_c7c241a5): a secret with a line
    // break is never written; the profile asks again on expiry instead.
    let mut reprompt = false;
    let mut notice: Option<String> = None;
    let (auth_mode, secrets, username) = match flow {
        Flow::Token => {
            if guard_secret(&token).is_err() {
                reprompt = true;
                notice = Some(NEWLINE_TOKEN_NOTICE.to_owned());
            }
            let stored = if reprompt { None } else { Some(token.clone()) };
            (
                ProfileAuthMode::Token,
                // Token connects clear any stale session cookie (mobile
                // AuthManager.setSessionCookie(null) parity).
                ProfileSecrets::from_auth(ProfileAuthMode::Token, stored, None),
                None,
            )
        }
        Flow::Basic { .. } => (
            ProfileAuthMode::Ticket,
            ProfileSecrets::from_auth(ProfileAuthMode::Ticket, None, client.session_cookie()),
            Some(username.trim().to_owned()),
        ),
    };

    let store = ensure_store(state).await.map_err(UiError::plain)?;
    let id = persist_connection(&store, &endpoint, &name, auth_mode, secrets, username)
        .await
        .map_err(UiError::plain)?;

    if auth_mode == ProfileAuthMode::Ticket {
        let vault = vault_of(state);
        if guard_secret(&password).is_err() {
            reprompt = true;
            notice = Some(NEWLINE_PASSWORD_NOTICE.to_owned());
            // A rejected password must not leave an older one behind.
            let _ = vault.delete(id.clone()).await;
        } else if vault.save(id.clone(), password.clone()).await.is_err() {
            reprompt = true;
            notice = Some(KEYRING_UNAVAILABLE_NOTICE.to_owned());
        }
    }
    if reprompt {
        set_reprompt(&store, &id, true)?;
    }

    let profile = store
        .snapshot()
        .by_id(&id)
        .cloned()
        .ok_or_else(|| UiError::plain("profile vanished after save"))?;
    Ok((store, profile, notice))
}

/// Restart parity: rebuild the REST client FROM THE STORED credentials only
/// (token or session cookie — never the password, which is not persisted)
/// and verify the REST surface before entering the connected state.
async fn connect_saved_flow(
    state: &Arc<Mutex<EngineState>>,
    id: String,
) -> Result<(ProfileStore, ConnectionProfile, Option<String>), UiError> {
    let store = ensure_store(state).await.map_err(UiError::plain)?;
    let profile = store
        .snapshot()
        .by_id(&id)
        .cloned()
        .ok_or_else(|| UiError::plain(format!("unknown connection profile {id:?}")))?;
    let secrets = store.secrets_for(&id);

    let endpoint =
        ServerEndpoint::parse(&profile.base_url).map_err(|e| UiError::plain(e.to_string()))?;
    match profile.auth_mode {
        ProfileAuthMode::Token => {
            let token = acquire_token(&endpoint, secrets.token.clone()).await?;
            if secrets.token.as_deref() != Some(token.as_str()) {
                save_token(&store, &profile, &token)?;
            }
        }
        ProfileAuthMode::Ticket => {
            let cookie = secrets
                .session_cookie
                .clone()
                .filter(|c| !c.trim().is_empty());
            if let Some(cookie) = cookie {
                let client = ticket_client(endpoint.clone(), &cookie)?;
                match verify_session(&client).await {
                    Ok(()) => {}
                    // Expired cookie: renew below. Anything else is final.
                    Err(error) if error.auth_stale => {
                        return silent_relogin(state, &store, &profile, endpoint).await;
                    }
                    Err(error) => return Err(error),
                }
            } else {
                return silent_relogin(state, &store, &profile, endpoint).await;
            }
        }
    }
    store
        .set_selected(Some(&profile.id))
        .map_err(|e| UiError::plain(e.to_string()))?;
    Ok((store, profile, None))
}

/// Gated profile whose session cookie expired (or is missing): sign in again
/// with the username and the password from the keyring, without asking. The
/// password is used only for this login call and is never logged. Falls back
/// to a password prompt when the profile says so, the keyring is locked or
/// unavailable, nothing is stored, or the stored password is rejected.
async fn silent_relogin(
    state: &Arc<Mutex<EngineState>>,
    store: &ProfileStore,
    profile: &ConnectionProfile,
    endpoint: ServerEndpoint,
) -> Result<(ProfileStore, ConnectionProfile, Option<String>), UiError> {
    if profile.reprompt_on_expiry {
        return Err(password_prompt(PROMPT_NO_STORED_MESSAGE));
    }
    let username = profile
        .username
        .clone()
        .filter(|u| !u.trim().is_empty())
        .ok_or_else(|| password_prompt(PROMPT_NO_STORED_MESSAGE))?;
    let password = match vault_of(state).load(profile.id.clone()).await {
        Ok(Some(password)) if !password.is_empty() => password,
        // Locked, unavailable, or nothing stored: the user types it instead.
        _ => return Err(password_prompt(PROMPT_NO_STORED_MESSAGE)),
    };

    let client = RestClient::builder(endpoint)
        .auth_mode(AuthMode::Basic {
            username: username.clone(),
            password: password.clone(),
        })
        .build()
        .map_err(|e| rest_error_to_ui(&e, ErrorCtx::Reconnect))?;
    match client.login_basic(&username, &password, None).await {
        Ok(()) => {}
        Err(RestError::AuthExpired { .. }) => {
            return Err(password_prompt(PROMPT_REJECTED_MESSAGE));
        }
        Err(e) => return Err(rest_error_to_ui(&e, ErrorCtx::Login)),
    }
    drop(password);
    verify_session(&client).await.map_err(|error| {
        if error.auth_stale {
            password_prompt(PROMPT_REJECTED_MESSAGE)
        } else {
            error
        }
    })?;

    let secrets = ProfileSecrets::from_auth(ProfileAuthMode::Ticket, None, client.session_cookie());
    store
        .upsert(profile.clone(), Some(secrets))
        .map_err(|e| UiError::plain(e.to_string()))?;
    store
        .set_selected(Some(&profile.id))
        .map_err(|e| UiError::plain(e.to_string()))?;
    let renewed = store
        .snapshot()
        .by_id(&profile.id)
        .cloned()
        .ok_or_else(|| UiError::plain("profile vanished after renewal"))?;
    Ok((store.clone(), renewed, None))
}

/// Gated client that replays a saved session cookie (no password).
fn ticket_client(endpoint: ServerEndpoint, cookie: &str) -> Result<RestClient, UiError> {
    let client = RestClient::builder(endpoint)
        .auth_mode(AuthMode::Basic {
            username: String::new(),
            password: String::new(),
        })
        .build()
        .map_err(|e| rest_error_to_ui(&e, ErrorCtx::Reconnect))?;
    client.set_session_cookie(Some(cookie));
    Ok(client)
}

/// Connected-state gate: the REST surface must answer `GET api/sessions`.
async fn verify_session(client: &RestClient) -> Result<(), UiError> {
    let _: Value = client
        .get_json("api/sessions")
        .await
        .map_err(|e| rest_error_to_ui(&e, ErrorCtx::Reconnect))?;
    Ok(())
}

fn password_prompt(message: &str) -> UiError {
    UiError {
        message: message.to_owned(),
        auth_stale: false,
        needs_password: true,
    }
}

fn vault_of(state: &Arc<Mutex<EngineState>>) -> Arc<dyn PasswordVault> {
    Arc::clone(&state.lock().expect("engine state poisoned").vault)
}

fn set_reprompt(store: &ProfileStore, id: &str, value: bool) -> Result<(), UiError> {
    let mut profile = store
        .snapshot()
        .by_id(id)
        .cloned()
        .ok_or_else(|| UiError::plain("profile vanished after save"))?;
    profile.reprompt_on_expiry = value;
    store
        .upsert(profile, None)
        .map_err(|e| UiError::plain(e.to_string()))
}

/// Put the sign-in form in password mode for a profile whose saved sign-in
/// cannot be renewed: probe its URL (so the gate and provider are known) and
/// publish the probe with the username to prefill. A failed probe is
/// reported as a probe failure instead.
async fn prepare_password_prompt(
    state: &Arc<Mutex<EngineState>>,
    tx: &Sender<EngineEvent>,
    id: &str,
) {
    let Ok(store) = ensure_store(state).await else {
        return;
    };
    let Some(profile) = store.snapshot().by_id(id).cloned() else {
        return;
    };
    match probe_url(&profile.base_url).await {
        Ok((mut payload, probe_state)) => {
            payload.username = profile.username.clone();
            state.lock().expect("engine state poisoned").probe = Some(probe_state);
            let mut event = EngineEvent::ok(EventKind::Probe);
            event.probe = Some(payload);
            send(tx, event);
        }
        Err(error) => send(tx, EngineEvent::fail(EventKind::Probe, error)),
    }
}

/// Caller-driven single-shot stale-token recovery (mobile `refreshIfStale`
/// parity, no in-client retry): re-extract the SPA token, validate it, save
/// it, reconnect once.
async fn refresh_saved_flow(
    state: &Arc<Mutex<EngineState>>,
    id: String,
) -> Result<(ProfileStore, ConnectionProfile, Option<String>), UiError> {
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
    let stored = store.secrets_for(&profile.id).token;
    let token = acquire_token(&endpoint, stored.clone()).await?;
    if stored.as_deref() != Some(token.as_str()) {
        save_token(&store, &profile, &token)?;
    }
    store
        .set_selected(Some(&profile.id))
        .map_err(|e| UiError::plain(e.to_string()))?;
    Ok((store, profile, None))
}

/// Token-mode credential acquisition shared by `connect_saved` and
/// `refresh_saved`. Same order as the chat WS `WireAuth::acquire`: SPA re-mint
/// first (loopback dashboards re-issue their token per start), stored token as
/// the fallback. Each candidate is verified against `api/sessions` before it
/// is accepted; a re-minted token that the dashboard rejects falls through to
/// the stored one. Both failing is the stale-token prompt. Token values are
/// never logged.
async fn acquire_token(
    endpoint: &ServerEndpoint,
    stored: Option<String>,
) -> Result<String, UiError> {
    let mint = RestClient::builder(endpoint.clone())
        .build()
        .map_err(|e| rest_error_to_ui(&e, ErrorCtx::Reconnect))?;
    if let Ok(fresh) = mint.refresh_spa_token().await
        && verify_token(endpoint, &fresh).await.is_ok()
    {
        return Ok(fresh);
    }
    let stored = stored
        .filter(|t| !t.trim().is_empty())
        .ok_or_else(UiError::stale)?;
    verify_token(endpoint, &stored).await?;
    Ok(stored)
}

/// Connected-state check for one token: `GET api/sessions` with it as bearer.
async fn verify_token(endpoint: &ServerEndpoint, token: &str) -> Result<(), UiError> {
    let client = RestClient::builder(endpoint.clone())
        .auth_mode(AuthMode::Token {
            token: token.to_owned(),
        })
        .build()
        .map_err(|e| rest_error_to_ui(&e, ErrorCtx::Reconnect))?;
    verify_session(&client).await
}

/// Persist a token-mode token, keeping the profile's other secrets.
fn save_token(
    store: &ProfileStore,
    profile: &ConnectionProfile,
    token: &str,
) -> Result<(), UiError> {
    let secrets = store
        .secrets_for(&profile.id)
        .merged_with(ProfileAuthMode::Token, Some(token.to_owned()));
    store
        .upsert(profile.clone(), Some(secrets))
        .map_err(|e| UiError::plain(e.to_string()))
}

/// Publish the outcome: refreshed profile list + the op result carrying the
/// saved (re)connected profile. The list event goes first so the GUI ends
/// on the state transition (connected), not the list.
async fn finish_connect(
    tx: &Sender<EngineEvent>,
    kind: EventKind,
    target_id: Option<String>,
    result: Result<(ProfileStore, ConnectionProfile, Option<String>), UiError>,
) {
    match result {
        Ok((store, profile, notice)) => {
            let view = profile_view(&profile);
            send(tx, profiles_event(&store));
            let mut done = EngineEvent::ok(kind);
            done.profile = Some(view);
            done.notice = notice;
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
                    username: None,
                    reprompt_on_expiry: false,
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

#[cfg(test)]
mod credential_tests {
    //! Keyring policy + silent re-login (QoL t_c7c241a5). The vault is an
    //! in-memory fake; the gateway is a wiremock server.
    use super::*;
    use hermes_store::{VaultError, VaultFuture};
    use std::collections::HashMap;
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[derive(Default)]
    struct VaultInner {
        items: HashMap<String, String>,
        unavailable: bool,
        loads: usize,
    }

    #[derive(Clone, Default)]
    struct FakeVault(Arc<Mutex<VaultInner>>);

    impl FakeVault {
        fn with_password(profile_id: &str, password: &str) -> Self {
            let vault = Self::default();
            vault
                .0
                .lock()
                .unwrap()
                .items
                .insert(profile_id.to_owned(), password.to_owned());
            vault
        }

        fn unavailable() -> Self {
            let vault = Self::default();
            vault.0.lock().unwrap().unavailable = true;
            vault
        }

        fn stored(&self, profile_id: &str) -> Option<String> {
            self.0.lock().unwrap().items.get(profile_id).cloned()
        }

        fn loads(&self) -> usize {
            self.0.lock().unwrap().loads
        }
    }

    impl PasswordVault for FakeVault {
        fn save(&self, profile_id: String, password: String) -> VaultFuture<()> {
            let inner = Arc::clone(&self.0);
            Box::pin(async move {
                let mut inner = inner.lock().unwrap();
                if inner.unavailable {
                    return Err(VaultError::Unavailable("fake keyring".to_owned()));
                }
                inner.items.insert(profile_id, password);
                Ok(())
            })
        }

        fn load(&self, profile_id: String) -> VaultFuture<Option<String>> {
            let inner = Arc::clone(&self.0);
            Box::pin(async move {
                let mut inner = inner.lock().unwrap();
                inner.loads += 1;
                if inner.unavailable {
                    return Err(VaultError::Unavailable("fake keyring".to_owned()));
                }
                Ok(inner.items.get(&profile_id).cloned())
            })
        }

        fn delete(&self, profile_id: String) -> VaultFuture<()> {
            let inner = Arc::clone(&self.0);
            Box::pin(async move {
                inner.lock().unwrap().items.remove(&profile_id);
                Ok(())
            })
        }
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Runtime::new().expect("test runtime")
    }

    fn temp_profiles(tag: &str) -> std::path::PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "hermes-credential-test-{tag}-{seq}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("profiles dir");
        dir
    }

    /// Engine state without a tokio runtime of its own: the flows only need
    /// the state, and a runtime cannot be dropped inside the test runtime.
    fn engine_with(tag: &str, vault: FakeVault) -> (Arc<Mutex<EngineState>>, std::path::PathBuf) {
        let dir = temp_profiles(tag);
        let state = Arc::new(Mutex::new(EngineState {
            store: None,
            store_error: None,
            probe: None,
            profiles_dir: Some(dir.clone()),
            vault: Arc::new(vault),
        }));
        (state, dir)
    }

    fn base_of(server: &MockServer) -> String {
        format!("http://127.0.0.1:{}/", server.address().port())
    }

    fn set_gated_probe(state: &Arc<Mutex<EngineState>>, base_url: String) {
        state.lock().unwrap().probe = Some(ProbeState {
            base_url,
            gating: true,
            providers: vec![ProviderView {
                name: "basic".to_owned(),
                display: "Basic".to_owned(),
                supports_password: true,
            }],
            suggested_token: None,
        });
    }

    fn seed_ticket_profile(
        dir: &std::path::Path,
        id: &str,
        port: u16,
        username: Option<&str>,
        reprompt: bool,
        cookie: Option<&str>,
    ) {
        let store = ProfileStore::open(dir).expect("open profiles");
        store
            .upsert(
                ConnectionProfile {
                    id: id.to_owned(),
                    name: "seeded".to_owned(),
                    host: "127.0.0.1".to_owned(),
                    port,
                    base_url: format!("http://127.0.0.1:{port}/"),
                    auth_mode: ProfileAuthMode::Ticket,
                    username: username.map(ToOwned::to_owned),
                    reprompt_on_expiry: reprompt,
                },
                Some(ProfileSecrets {
                    token: None,
                    session_cookie: cookie.map(ToOwned::to_owned),
                }),
            )
            .expect("seed profile");
        store.set_selected(Some(id)).expect("select seeded profile");
    }

    /// Session check: the new cookie is accepted, the old one is expired.
    async fn mount_sessions(server: &MockServer) {
        Mock::given(method("GET"))
            .and(path("/api/sessions"))
            .and(header("cookie", "hermes_session_at=sess-new"))
            .respond_with(ResponseTemplate::new(200).set_body_string("[]"))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/sessions"))
            .and(header("cookie", "hermes_session_at=sess-old"))
            .respond_with(ResponseTemplate::new(401).set_body_string("{\"detail\":\"stale\"}"))
            .mount(server)
            .await;
    }

    /// Password login: `password` gets a fresh cookie, anything else 401.
    /// `expected` is how many times the login may be hit (0 = must not run).
    async fn mount_login(server: &MockServer, password: &str, expected: u64) {
        Mock::given(method("POST"))
            .and(path("/auth/password-login"))
            .and(body_partial_json(
                serde_json::json!({"username": "admin", "password": password}),
            ))
            .respond_with(
                ResponseTemplate::new(200)
                    .append_header("Set-Cookie", "hermes_session_at=sess-new; Path=/; HttpOnly"),
            )
            .expect(expected)
            .mount(server)
            .await;
        Mock::given(method("POST"))
            .and(path("/auth/password-login"))
            .respond_with(ResponseTemplate::new(401).set_body_string("{\"detail\":\"bad\"}"))
            .mount(server)
            .await;
    }

    async fn connect_admin(
        state: &Arc<Mutex<EngineState>>,
        password: &str,
    ) -> Result<(ProfileStore, ConnectionProfile, Option<String>), UiError> {
        connect_flow(
            state,
            String::new(),
            String::new(),
            "admin".to_owned(),
            password.to_owned(),
            String::new(),
        )
        .await
    }

    #[test]
    fn newline_password_is_never_stored_and_marks_reprompt() {
        runtime().block_on(async {
            let server = MockServer::start().await;
            mount_sessions(&server).await;
            mount_login(&server, "pa\nss", 1).await;
            let vault = FakeVault::default();
            let (state, _dir) = engine_with("newline-pw", vault.clone());
            set_gated_probe(&state, base_of(&server));

            let (store, profile, notice) = connect_admin(&state, "pa\nss")
                .await
                .expect("connect succeeds; only the stored copy is refused");
            assert_eq!(
                vault.stored(&profile.id),
                None,
                "password must not be stored"
            );
            assert!(profile.reprompt_on_expiry);
            assert_eq!(profile.username.as_deref(), Some("admin"));
            assert_eq!(notice.as_deref(), Some(NEWLINE_PASSWORD_NOTICE));
            // The session itself still works and is saved for this run.
            assert!(store.secrets_for(&profile.id).session_cookie.is_some());
        });
    }

    #[test]
    fn carriage_return_password_is_refused_too() {
        runtime().block_on(async {
            let server = MockServer::start().await;
            mount_sessions(&server).await;
            mount_login(&server, "pa\rss", 1).await;
            let vault = FakeVault::default();
            let (state, _dir) = engine_with("cr-pw", vault.clone());
            set_gated_probe(&state, base_of(&server));
            let (_, profile, _) = connect_admin(&state, "pa\rss").await.expect("connect");
            assert_eq!(vault.stored(&profile.id), None);
            assert!(profile.reprompt_on_expiry);
        });
    }

    #[test]
    fn ordinary_password_is_stored_and_no_reprompt() {
        runtime().block_on(async {
            let server = MockServer::start().await;
            mount_sessions(&server).await;
            mount_login(&server, "correct-pw", 1).await;
            let vault = FakeVault::default();
            let (state, _dir) = engine_with("store-pw", vault.clone());
            set_gated_probe(&state, base_of(&server));
            let (_, profile, notice) = connect_admin(&state, "correct-pw").await.expect("connect");
            assert_eq!(vault.stored(&profile.id).as_deref(), Some("correct-pw"));
            assert!(!profile.reprompt_on_expiry);
            assert_eq!(notice, None);
        });
    }

    #[test]
    fn missing_keyring_on_connect_marks_reprompt_with_notice() {
        runtime().block_on(async {
            let server = MockServer::start().await;
            mount_sessions(&server).await;
            mount_login(&server, "correct-pw", 1).await;
            let (state, _dir) = engine_with("no-keyring-connect", FakeVault::unavailable());
            set_gated_probe(&state, base_of(&server));
            let (_, profile, notice) = connect_admin(&state, "correct-pw").await.expect("connect");
            assert!(profile.reprompt_on_expiry);
            assert_eq!(notice.as_deref(), Some(KEYRING_UNAVAILABLE_NOTICE));
        });
    }

    #[test]
    fn expired_cookie_renews_silently_from_the_keyring() {
        runtime().block_on(async {
            let server = MockServer::start().await;
            mount_sessions(&server).await;
            mount_login(&server, "correct-pw", 1).await;
            let vault = FakeVault::with_password("p-silent", "correct-pw");
            let (state, dir) = engine_with("silent-ok", vault.clone());
            seed_ticket_profile(
                &dir,
                "p-silent",
                server.address().port(),
                Some("admin"),
                false,
                Some("sess-old"),
            );

            let (store, profile, _) = connect_saved_flow(&state, "p-silent".to_owned())
                .await
                .expect("silent re-login succeeds without a prompt");
            assert_eq!(profile.id, "p-silent");
            assert_eq!(
                store.secrets_for("p-silent").session_cookie.as_deref(),
                Some("sess-new"),
                "the renewed cookie is persisted"
            );
            assert!(!profile.reprompt_on_expiry);
        });
    }

    #[test]
    fn locked_or_missing_keyring_falls_back_to_prompt() {
        runtime().block_on(async {
            let server = MockServer::start().await;
            mount_sessions(&server).await;
            // Must not be reached: no password is available to send.
            mount_login(&server, "correct-pw", 0).await;
            let (state, dir) = engine_with("silent-no-keyring", FakeVault::unavailable());
            seed_ticket_profile(
                &dir,
                "p-nokr",
                server.address().port(),
                Some("admin"),
                false,
                Some("sess-old"),
            );

            let error = connect_saved_flow(&state, "p-nokr".to_owned())
                .await
                .expect_err("no keyring means prompt");
            assert!(error.needs_password);
            assert!(
                !error.auth_stale,
                "ticket profiles never offer token refresh"
            );
            assert_eq!(error.message, PROMPT_NO_STORED_MESSAGE);
        });
    }

    #[test]
    fn nothing_stored_falls_back_to_prompt() {
        runtime().block_on(async {
            let server = MockServer::start().await;
            mount_sessions(&server).await;
            mount_login(&server, "correct-pw", 0).await;
            let (state, dir) = engine_with("silent-empty", FakeVault::default());
            seed_ticket_profile(
                &dir,
                "p-empty",
                server.address().port(),
                Some("admin"),
                false,
                Some("sess-old"),
            );
            let error = connect_saved_flow(&state, "p-empty".to_owned())
                .await
                .expect_err("empty keyring means prompt");
            assert!(error.needs_password);
        });
    }

    #[test]
    fn rejected_stored_password_falls_back_to_prompt() {
        runtime().block_on(async {
            let server = MockServer::start().await;
            mount_sessions(&server).await;
            // The stored "old-pw" hits the catch-all 401; the 200 mock must not run.
            mount_login(&server, "correct-pw", 0).await;
            let vault = FakeVault::with_password("p-stale", "old-pw");
            let (state, dir) = engine_with("silent-rejected", vault);
            seed_ticket_profile(
                &dir,
                "p-stale",
                server.address().port(),
                Some("admin"),
                false,
                Some("sess-old"),
            );
            let error = connect_saved_flow(&state, "p-stale".to_owned())
                .await
                .expect_err("wrong stored password means prompt");
            assert!(error.needs_password);
            assert_eq!(error.message, PROMPT_REJECTED_MESSAGE);
        });
    }

    #[test]
    fn reprompt_flag_skips_the_keyring_entirely() {
        runtime().block_on(async {
            let server = MockServer::start().await;
            mount_sessions(&server).await;
            mount_login(&server, "correct-pw", 0).await;
            let vault = FakeVault::with_password("p-flag", "correct-pw");
            let (state, dir) = engine_with("silent-flag", vault.clone());
            seed_ticket_profile(
                &dir,
                "p-flag",
                server.address().port(),
                Some("admin"),
                true,
                Some("sess-old"),
            );
            let error = connect_saved_flow(&state, "p-flag".to_owned())
                .await
                .expect_err("reprompt flag means prompt");
            assert!(error.needs_password);
            assert_eq!(
                vault.loads(),
                0,
                "keyring is not consulted when re-prompt is set"
            );
        });
    }

    #[test]
    fn live_cookie_skips_relogin() {
        runtime().block_on(async {
            let server = MockServer::start().await;
            mount_sessions(&server).await;
            mount_login(&server, "correct-pw", 0).await;
            let vault = FakeVault::with_password("p-live", "correct-pw");
            let (state, dir) = engine_with("silent-live", vault.clone());
            seed_ticket_profile(
                &dir,
                "p-live",
                server.address().port(),
                Some("admin"),
                false,
                Some("sess-new"),
            );
            let (_, profile, _) = connect_saved_flow(&state, "p-live".to_owned())
                .await
                .expect("a live cookie connects without login");
            assert_eq!(profile.id, "p-live");
            assert_eq!(vault.loads(), 0);
        });
    }

    #[test]
    fn newline_token_is_never_persisted() {
        runtime().block_on(async {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/api/sessions"))
                .respond_with(ResponseTemplate::new(200).set_body_string("[]"))
                .mount(&server)
                .await;
            let (state, dir) = engine_with("newline-token", FakeVault::default());
            state.lock().unwrap().probe = Some(ProbeState {
                base_url: base_of(&server),
                gating: false,
                providers: Vec::new(),
                suggested_token: None,
            });
            let result = connect_flow(
                &state,
                String::new(),
                "tok\nen".to_owned(),
                String::new(),
                String::new(),
                String::new(),
            )
            .await;
            // Either the header build refuses the token (connect fails) or the
            // connect succeeds without persisting it. Never a stored token.
            if let Ok((store, profile, _)) = result {
                assert_eq!(store.secrets_for(&profile.id).token, None);
            }
            let raw = std::fs::read_to_string(dir.join("profiles.toml")).unwrap_or_default();
            assert!(!raw.contains("tok\nen"));
        });
    }

    /// Token-mode profile with a stored token (restart parity, QoL
    /// t_e2392829). Returns the profile id.
    fn seed_token_profile(dir: &std::path::Path, port: u16, token: &str) -> String {
        let id = "token-profile".to_owned();
        let store = ProfileStore::open(dir).expect("open profiles");
        store
            .upsert(
                ConnectionProfile {
                    id: id.clone(),
                    name: "seeded".to_owned(),
                    host: "127.0.0.1".to_owned(),
                    port,
                    base_url: format!("http://127.0.0.1:{port}/"),
                    auth_mode: ProfileAuthMode::Token,
                    username: None,
                    reprompt_on_expiry: false,
                },
                Some(ProfileSecrets {
                    token: Some(token.to_owned()),
                    session_cookie: None,
                }),
            )
            .expect("seed token profile");
        store
            .set_selected(Some(&id))
            .expect("select seeded profile");
        id
    }

    /// Dashboard page that embeds `token` as the SPA session token.
    fn spa_page(token: &str) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_string(format!(
            "<script>__HERMES_SESSION_TOKEN__ = \"{token}\";</script>"
        ))
    }

    /// `api/sessions` accepts `good` as the bearer, rejects every other token.
    async fn mount_bearer(server: &MockServer, good: &str) {
        Mock::given(method("GET"))
            .and(path("/api/sessions"))
            .and(header("authorization", format!("Bearer {good}").as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_string("[]"))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/sessions"))
            .respond_with(ResponseTemplate::new(401).set_body_string("{\"detail\":\"stale\"}"))
            .mount(server)
            .await;
    }

    #[test]
    fn connect_saved_spa_remint_beats_stale_stored_token() {
        runtime().block_on(async {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/"))
                .respond_with(spa_page("fresh-tok"))
                .mount(&server)
                .await;
            mount_bearer(&server, "fresh-tok").await;
            let (state, dir) = engine_with("saved-remint", FakeVault::default());
            let id = seed_token_profile(&dir, server.address().port(), "stale-tok");

            let result = connect_saved_flow(&state, id.clone()).await;
            let (store, profile, _) = result.expect("re-mint connects despite stale stored token");
            assert_eq!(
                store.secrets_for(&profile.id).token.as_deref(),
                Some("fresh-tok"),
                "the re-minted token is persisted"
            );
        });
    }

    #[test]
    fn connect_saved_falls_back_to_valid_stored_token_when_spa_fails() {
        runtime().block_on(async {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/"))
                .respond_with(ResponseTemplate::new(500))
                .mount(&server)
                .await;
            mount_bearer(&server, "stored-tok").await;
            let (state, dir) = engine_with("saved-fallback", FakeVault::default());
            let id = seed_token_profile(&dir, server.address().port(), "stored-tok");

            let (store, profile, _) = connect_saved_flow(&state, id)
                .await
                .expect("valid stored token connects when the SPA mint fails");
            assert_eq!(
                store.secrets_for(&profile.id).token.as_deref(),
                Some("stored-tok"),
                "the stored token is kept as-is"
            );
        });
    }

    #[test]
    fn connect_saved_with_both_failing_reports_auth_stale() {
        runtime().block_on(async {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/"))
                .respond_with(ResponseTemplate::new(500))
                .mount(&server)
                .await;
            mount_bearer(&server, "some-other-tok").await;
            let (state, dir) = engine_with("saved-stale", FakeVault::default());
            let id = seed_token_profile(&dir, server.address().port(), "stale-tok");

            let error = connect_saved_flow(&state, id)
                .await
                .expect_err("both candidates rejected");
            assert!(error.auth_stale, "both failing is the stale-token prompt");
            assert_eq!(error.message, AUTH_STALE_MESSAGE);
        });
    }

    #[test]
    fn refresh_saved_uses_spa_remint_then_stored_token_fallback() {
        runtime().block_on(async {
            // SPA re-mint works and the stored token is stale: refresh persists the fresh one.
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/"))
                .respond_with(spa_page("fresh-tok"))
                .mount(&server)
                .await;
            mount_bearer(&server, "fresh-tok").await;
            let (state, dir) = engine_with("refresh-remint", FakeVault::default());
            let id = seed_token_profile(&dir, server.address().port(), "stale-tok");
            let (store, profile, _) = refresh_saved_flow(&state, id.clone())
                .await
                .expect("refresh with SPA re-mint");
            assert_eq!(
                store.secrets_for(&profile.id).token.as_deref(),
                Some("fresh-tok")
            );

            // SPA gone, stored token valid: refresh succeeds on the fallback.
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/"))
                .respond_with(ResponseTemplate::new(500))
                .mount(&server)
                .await;
            mount_bearer(&server, "stored-tok").await;
            let (state, dir) = engine_with("refresh-fallback", FakeVault::default());
            let id = seed_token_profile(&dir, server.address().port(), "stored-tok");
            refresh_saved_flow(&state, id)
                .await
                .expect("refresh falls back to the valid stored token");
        });
    }

    /// Next engine event matching `done` (inclusive), within 10 s.
    fn events_until(
        engine: &ConnectEngine,
        mut done: impl FnMut(&EngineEvent) -> bool,
    ) -> Vec<EngineEvent> {
        let rx = engine.receiver();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut seen = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let event = rx
                .lock()
                .expect("receiver")
                .recv_timeout(left)
                .expect("engine event before timeout");
            let stop = done(&event);
            seen.push(event);
            if stop {
                return seen;
            }
        }
    }

    /// Token-mode profile on `port` with `token`, optionally the default.
    fn seed_default_token(dir: &std::path::Path, id: &str, port: u16, token: &str, default: bool) {
        let store = ProfileStore::open(dir).expect("open profiles");
        store
            .upsert(
                ConnectionProfile {
                    id: id.to_owned(),
                    name: id.to_owned(),
                    host: "127.0.0.1".to_owned(),
                    port,
                    base_url: format!("http://127.0.0.1:{port}/"),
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
        if default {
            store.set_default(Some(id)).expect("mark default");
        }
    }

    #[test]
    fn launch_connects_to_the_default_profile_not_the_last_used() {
        // The engine owns a tokio runtime: it must never be created or dropped
        // inside `block_on`, so only the mock server setup runs on `rt`.
        let rt = runtime();
        let server = rt.block_on(MockServer::start());
        rt.block_on(mount_bearer(&server, "good-tok"));
        {
            let dir = temp_profiles("launch-default");
            // Last-used (selected) profile points at a dead port; the default
            // is the live server. Launch must pick the default.
            seed_default_token(&dir, "p-dead", 1, "dead-tok", false);
            seed_default_token(&dir, "p-live", server.address().port(), "good-tok", true);
            ProfileStore::open(&dir)
                .expect("open")
                .set_selected(Some("p-dead"))
                .expect("select");

            let engine = ConnectEngine::with_profiles_dir(dir.clone());
            assert!(
                engine.launch_default(),
                "a default exists, so launch starts"
            );
            let seen = events_until(&engine, |e| matches!(e.kind, EventKind::Connect));
            let launching = seen
                .iter()
                .find(|e| matches!(e.kind, EventKind::Launching))
                .expect("launching event");
            assert_eq!(launching.target_id.as_deref(), Some("p-live"));
            let done = seen.last().expect("connect event");
            assert!(done.ok, "default connects with its stored token");
            assert_eq!(done.profile.as_ref().expect("profile").id, "p-live");
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    #[test]
    fn launch_without_default_starts_nothing() {
        let dir = temp_profiles("launch-none");
        seed_default_token(&dir, "p-only", 9219, "seed-token", false);
        let engine = ConnectEngine::with_profiles_dir(dir.clone());
        assert!(!engine.launch_default());
        let rx = engine.receiver();
        // Only the saved-list publish from the engine's own reload arrives.
        let first = rx
            .lock()
            .expect("receiver")
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("profiles event");
        assert!(matches!(first.kind, EventKind::Profiles));
        assert!(
            rx.lock()
                .expect("receiver")
                .recv_timeout(std::time::Duration::from_millis(300))
                .is_err(),
            "no connect attempt without a default"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn launch_failure_reports_once_and_never_loops() {
        // Stored token is rejected and there is no SPA token to re-mint: one
        // attempt, one failure, then the connect screen takes over. The engine
        // runtime is never created or dropped inside `block_on` (see above).
        let rt = runtime();
        let server = rt.block_on(MockServer::start());
        rt.block_on(mount_bearer(&server, "fresh-only"));
        {
            let dir = temp_profiles("launch-fail");
            seed_default_token(&dir, "p-stale", server.address().port(), "stale-tok", true);

            let engine = ConnectEngine::with_profiles_dir(dir.clone());
            assert!(engine.launch_default());
            let seen = events_until(&engine, |e| matches!(e.kind, EventKind::Connect));
            let failed = seen.last().expect("connect event");
            assert!(!failed.ok);
            assert_eq!(failed.target_id.as_deref(), Some("p-stale"));
            let error = failed.error.as_ref().expect("error");
            assert!(
                error.auth_stale,
                "rejected token surfaces the stale message"
            );
            assert_eq!(error.message, AUTH_STALE_MESSAGE);

            // No retry: no second Connect event follows.
            let rx = engine.receiver();
            let extra = rx
                .lock()
                .expect("receiver")
                .recv_timeout(std::time::Duration::from_millis(400));
            assert!(
                !matches!(&extra, Ok(e) if matches!(e.kind, EventKind::Connect)),
                "launch must not retry"
            );
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    #[test]
    fn set_default_marks_and_clears_and_refuses_unknown_ids() {
        let dir = temp_profiles("set-default");
        seed_default_token(&dir, "p-x", 9221, "seed-token", false);
        let engine = ConnectEngine::with_profiles_dir(dir.clone());
        let _ = events_until(&engine, |e| matches!(e.kind, EventKind::Profiles));

        engine.set_default(Some("p-x"));
        let set = events_until(&engine, |e| matches!(e.kind, EventKind::Default));
        let ok = set.last().expect("default event");
        assert!(ok.ok);
        assert_eq!(
            ok.profiles.as_ref().expect("payload").default_id.as_deref(),
            Some("p-x")
        );

        engine.set_default(None);
        let cleared = events_until(&engine, |e| matches!(e.kind, EventKind::Default));
        let ok = cleared.last().expect("default event");
        assert!(ok.ok);
        assert_eq!(ok.profiles.as_ref().expect("payload").default_id, None);

        engine.set_default(Some("ghost"));
        let refused = events_until(&engine, |e| matches!(e.kind, EventKind::Default));
        let fail = refused.last().expect("default event");
        assert!(!fail.ok, "unknown id is refused");
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod refresh_offer_tests {
    use super::*;

    fn profile(auth_mode: ProfileAuthMode) -> ConnectionProfile {
        ConnectionProfile {
            id: "p-refresh".to_owned(),
            name: "refresh".to_owned(),
            host: "127.0.0.1".to_owned(),
            port: 9119,
            base_url: "http://127.0.0.1:9119/".to_owned(),
            auth_mode,
            username: None,
            reprompt_on_expiry: false,
        }
    }

    #[test]
    fn token_mode_offers_refresh() {
        assert!(token_refresh_offered(ProfileAuthMode::Token));
        assert!(profile_view(&profile(ProfileAuthMode::Token)).token_refresh);
    }

    #[test]
    fn ticket_mode_never_offers_refresh() {
        assert!(!token_refresh_offered(ProfileAuthMode::Ticket));
        let view = profile_view(&profile(ProfileAuthMode::Ticket));
        assert!(!view.token_refresh);
        assert_eq!(view.auth_label, "basic-auth");
    }
}
