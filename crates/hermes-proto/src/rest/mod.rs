//! REST auth client for the Hermes dashboard: probe / token / basic + cookie.
//!
//! Desktop port of the mobile REST auth stack (`data/remote/ApiClient.kt`,
//! `AuthLoginViewModel.kt`, `TokenRefreshAuthenticator.kt`,
//! `DashboardSessionTokenRefresher.kt`, `CookieSerialization.kt`); traced facts
//! live in `docs/protocol-notes.md` ("Gateway REST API + auth", card T4).
//!
//! Contract highlights:
//! - Token mode stamps `Authorization: Bearer <token>` (blank token ⇒ no
//!   header); Basic (gated) mode NEVER stamps `Authorization` — the dashboard
//!   401s cookie-auth requests that also carry one — and replays only the
//!   captured `hermes_session_at` session-cookie family.
//! - Redirects are never followed; any 3xx surfaces as a typed
//!   [`RestError::Redirect`].
//! - 401 surfaces as typed [`RestError::AuthExpired`] immediately — no
//!   in-client retry, no silent auth loop. The SPA token re-extract is
//!   available to callers as an explicit single-shot
//!   [`RestClient::refresh_spa_token`] (mobile `refreshIfStale` semantics).

use std::collections::HashMap;
use std::fmt;
use std::sync::Mutex;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub mod analytics;
pub mod config;
pub mod cron;
pub mod endpoint;
pub mod kanban;
pub mod mcp;
pub mod messaging;
pub mod model;
pub mod plugins;
pub mod skills;

pub use endpoint::{EndpointError, ServerEndpoint};

// Re-exports of the typed REST surfaces (impl blocks live with their models):
// `rest::CronJob` etc., mirroring `rest::AuthMode` visibility above.
pub use analytics::{
    AnalyticsDailyEntry, AnalyticsModelEntry, AnalyticsResponse, AnalyticsSkillEntry,
    AnalyticsSkills, AnalyticsSkillsSummary, AnalyticsToolUsage, AnalyticsTotals,
    ModelsAnalyticsModelEntry, ModelsAnalyticsResponse, ModelsAnalyticsTotals,
};
pub use config::{
    ActionResponse, ActionStatusResponse, ConfigSchemaResponse, ConfigUpdateRequest,
    CredentialPoolAddRequest, CredentialPoolEntry, CredentialPoolProvider, CredentialPoolResponse,
    EnvVarConfig, EnvVarDeleteRequest, EnvVarRevealRequest, EnvVarRevealResponse, EnvVarUpdate,
    RawConfigResponse, SchemaField, UpdateRawConfigRequest,
};
pub use cron::{
    CreateCronJobRequest, CronBlueprint, CronBlueprintField, CronBlueprintListResponse, CronJob,
    CronJobFireError, CronJobRepeat, DeliveryTarget, DeliveryTargetsResponse,
    InstantiateBlueprintRequest, UpdateCronJobRequest,
};
pub use kanban::{
    ChildTaskResult, DispatchResult, KanbanAttachment, KanbanBoard, KanbanBoardResponse,
    KanbanBoardsResponse, KanbanColumn, KanbanComment, KanbanDetailEvent, KanbanRun, KanbanTask,
    KanbanTaskDetailResponse, KanbanTaskFull, TaskDiagnostic, TaskDiagnosticAction, TaskLinkCounts,
    TaskLinks, TaskProgress, TaskWarnings, UpdateTaskBody, UpdateTaskResponse, WorkerLog,
};
pub use mcp::{McpServerRow, McpServersResponse};
pub use messaging::{MessagingPlatform, MessagingPlatformResponse, RelayChip, relay_chip_for};
pub use model::{
    ActiveProfileResponse, AuxiliaryModelsResponse, AuxiliaryTaskAssignment, MainModelAssignment,
    MoaConfigPreset, MoaConfigResponse, MoaModelSlot, ModelAssignmentRequest,
    ModelAssignmentResponse, ModelCapabilities, ModelInfoResponse, ModelOptionsResponse,
    ModelProvider, OAuthCancelResponse, OAuthPollResponse, OAuthProvider, OAuthProviderStatus,
    OAuthProvidersResponse, OAuthStartResponse, OAuthSubmitRequest, OAuthSubmitResponse,
    ProfileInfo, ProfilesResponse, ProviderLimit, ProviderUsage, SetActiveProfileRequest, Toolset,
    ToolsetConfigResponse, ToolsetEnvUpdateRequest, ToolsetEnvUpdateResponse, ToolsetEnvVar,
    ToolsetPostSetupRequest, ToolsetPostSetupResponse, ToolsetProvider,
    ToolsetProviderSelectRequest, ToolsetProviderSelectResponse, ToolsetToggleRequest,
    UpdateProfileModelRequest, UsageWindow, with_model_info_capabilities,
};
pub use plugins::{
    AgentPluginInstallBody, DashboardPluginMeta, PluginCatalogCapabilities, PluginCatalogEntry,
    PluginCatalogRemovedEntry, PluginCatalogResponse, PluginInfo, PluginManifestData,
    PluginProvidersPutRequest, PluginTabInfo, PluginUpdateRequest, PluginUpdateResult,
    PluginVisibilityRequest, PluginsHubProviders, PluginsHubResponse, ProviderOption,
};
pub use skills::{
    HubSkill, LockSkillRequest, LockSkillResponse, SaveSkillContentRequest, Skill,
    SkillContentResponse, SkillHubInstallRequest, SkillHubInstalledEntry, SkillHubPreviewResponse,
    SkillHubSearchResponse, SkillHubSource, SkillHubSourcesResponse, SkillHubUninstallRequest,
    SkillScanFinding, SkillScanResponse, ToggleSkillRequest,
};

/// Non-interactive service credential provider; never a sign-in option
/// (mobile `AuthProviders.kt`).
pub const DRAIN_PROVIDER: &str = "drain-secret";

/// Session cookie name (mobile `CookieSerialization.kt`).
pub const SESSION_COOKIE_NAME: &str = "hermes_session_at";

/// Session cookie family, strictest-first (mobile `SESSION_COOKIE_NAMES`):
/// root-facing HTTPS, HTTPS behind a reverse-proxy path prefix, then the bare
/// name. Reads and replays pick the first one present.
pub const SESSION_COOKIE_NAMES: [&str; 3] = [
    "__Host-hermes_session_at",
    "__Secure-hermes_session_at",
    SESSION_COOKIE_NAME,
];

const SPA_TOKEN_MARKER: &str = "__HERMES_SESSION_TOKEN__";

/// Process-wide callback fired when a gated (Basic-mode) client sees the
/// dashboard rotate its session cookie: `(canonical base URL, new value)`.
/// The app installs one that persists the value to the saved profile, so a
/// restart replays the live cookie instead of the one from the original login.
pub type SessionRotationHook = fn(base_url: &str, cookie: &str);

static SESSION_ROTATION_HOOK: std::sync::OnceLock<SessionRotationHook> = std::sync::OnceLock::new();

/// Install the rotation hook once per process (later calls are ignored).
pub fn set_session_rotation_hook(hook: SessionRotationHook) {
    let _ = SESSION_ROTATION_HOOK.set(hook);
}

fn notify_session_rotated(base_url: &str, cookie: &str) {
    if let Some(hook) = SESSION_ROTATION_HOOK.get() {
        hook(base_url, cookie);
    }
}

/// Strictest-first session cookie present in the jar (replay order).
fn strictest_pair(jar: &HashMap<&'static str, String>) -> Option<(String, String)> {
    SESSION_COOKIE_NAMES
        .iter()
        .find_map(|n| jar.get(n).map(|v| ((*n).to_owned(), v.clone())))
}
/// Mobile scans at most 64 KB of the dashboard page for the embedded token
/// (`DashboardSessionTokenRefresher.MAX_BODY_BYTES`).
const SPA_TOKEN_SCAN_BYTES: usize = 64 * 1024;

/// Shared (non-probe) request timeout — mobile base read timeout.
const REST_TIMEOUT: Duration = Duration::from_secs(30);
/// Probe + login + SPA extraction timeout — mobile probe client.
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// How this client authenticates against the dashboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthMode {
    /// Loopback / `--insecure` dashboard: every call carries
    /// `Authorization: Bearer <token>` (a blank token sends no header,
    /// mirroring mobile's `isNullOrBlank` branch).
    Token { token: String },
    /// Gated (LAN bind behind basic-auth credentials): the session cookie
    /// obtained by [`RestClient::login_basic`] is the sole credential
    /// (mobile issue #470 — no `Authorization` header in this mode).
    Basic { username: String, password: String },
}

/// Typed REST error surface (port of mobile `NetworkResult.kt` +
/// desktop decisions from card T4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestError {
    /// Transport failure (DNS, connect, timeout) — the dashboard did not
    /// answer. Maps to mobile's `Connection`/unreachable states.
    Connection { message: String },
    /// A redirect response that the client deliberately did not follow.
    Redirect { location: Option<url::Url> },
    /// HTTP status other than 401/3xx. `message` prefers the FastAPI-style
    /// `{"detail": "…"}` body field (mobile `mapHttpError`).
    Http { code: u16, message: String },
    /// HTTP 401 — credentials went stale (dashboard restart regenerates the
    /// session token; gate-down tokens age with server restarts). Callers must
    /// re-authenticate: the client never retries on its own. Maps to mobile's
    /// `AuthExpired`.
    AuthExpired { message: String },
    /// The response was not the expected JSON shape.
    Decode { message: String },
    /// Local URL/path problem (`ServerEndpoint`).
    Endpoint { message: String },
    /// Local validation of caller-supplied login fields failed.
    Input { message: String },
}

impl fmt::Display for RestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connection { message } => write!(f, "connection failure: {message}"),
            Self::Redirect { location } => match location {
                Some(loc) => write!(f, "redirect not followed: {loc}"),
                None => write!(f, "redirect not followed (no Location header)"),
            },
            Self::Http { code, message } => write!(f, "HTTP {code}: {message}"),
            Self::AuthExpired { message } => write!(f, "authentication expired: {message}"),
            Self::Decode { message } => write!(f, "unexpected response body: {message}"),
            Self::Endpoint { message } => write!(f, "invalid endpoint or path: {message}"),
            Self::Input { message } => write!(f, "invalid input: {message}"),
        }
    }
}

impl std::error::Error for RestError {}

/// Typed subset of `GET api/status` the probe relies on (mobile
/// `StatusResponse.kt` carries the full set; unknown fields are ignored).
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct StatusInfo {
    pub auth_required: bool,
    pub auth_providers: Vec<String>,
    pub auth_flows: Vec<String>,
}

/// One interactive sign-in option the dashboard advertises (mobile
/// `AuthProviderOption`): password providers use the in-app form; the rest are
/// system-browser flows (not ported).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthProvider {
    pub name: String,
    pub display_name: String,
    pub supports_password: bool,
}

#[derive(Debug, Deserialize)]
struct ProvidersBody {
    #[serde(default)]
    providers: Vec<ProviderWire>,
}

#[derive(Debug, Deserialize)]
struct ProviderWire {
    name: Option<String>,
    display_name: Option<String>,
    #[serde(default)]
    supports_password: bool,
}

fn provider_from_wire(wire: ProviderWire) -> Option<AuthProvider> {
    let name = wire.name?.trim().to_owned();
    if name.is_empty() || name == DRAIN_PROVIDER {
        return None;
    }
    let display_name = wire
        .display_name
        .map(|d| d.trim().to_owned())
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| name.clone());
    Some(AuthProvider {
        name,
        display_name,
        supports_password: wire.supports_password,
    })
}

/// Fallback for gateways without `GET api/auth/providers`: only `basic` is
/// known to take a password; anything else needs the browser (mobile
/// `providersFromStatusNames`).
pub fn providers_from_status_names(names: &[String]) -> Vec<AuthProvider> {
    names
        .iter()
        .filter(|n| n.as_str() != DRAIN_PROVIDER)
        .map(|n| AuthProvider {
            name: n.clone(),
            display_name: n.clone(),
            supports_password: n == "basic",
        })
        .collect()
}

/// What the probe concluded about the dashboard's auth gate.
#[derive(Debug, Clone, PartialEq)]
pub enum Gate {
    /// `auth_required == false` — loopback / `--insecure` bind. `spa_token` is
    /// the session token embedded in the dashboard SPA when found.
    Open { spa_token: Option<String> },
    /// Gate engaged (LAN bind): sign-in options in advertisement order.
    Gated { providers: Vec<AuthProvider> },
}

/// Result of [`RestClient::probe`].
#[derive(Debug, Clone, PartialEq)]
pub struct ProbeResult {
    pub status: StatusInfo,
    pub gate: Gate,
    /// `native_pkce` advertised in the status `auth_flows` (browser sign-in
    /// supported). The browser flow itself is NOT ported to desktop.
    pub browser_supported: bool,
}

impl ProbeResult {
    /// Auth mode to auto-fill after a probe: token mode with the embedded SPA
    /// token (loopback), or None when credentials must come from the user
    /// (gated dashboard — caller drives [`RestClient::login_basic`]). Mirrors
    /// mobile `DashboardAuthMode::TOKEN_ONLY` vs `BASIC_AUTH/ALL/BROWSER`.
    pub fn suggested_auth_mode(&self) -> Option<AuthMode> {
        match &self.gate {
            Gate::Open { spa_token } => Some(AuthMode::Token {
                token: spa_token.clone().unwrap_or_default(),
            }),
            Gate::Gated { .. } => None,
        }
    }
}

/// Server-side log filters for `GET api/logs` (mobile `LogsFilters`,
/// `ui/logs/LogsViewModel.kt`): they mirror the desktop dashboard's own
/// LogsPage (`file=&lines=&level=&component=`). Defaults are the mobile
/// defaults; ALL four pairs ride every call — default values are values,
/// never omissions (mobile Retrofit default-args parity).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogFilters {
    pub file: String,
    pub level: String,
    pub component: String,
    /// Requested tail length (mobile: Int).
    pub lines: i64,
}

impl Default for LogFilters {
    fn default() -> Self {
        Self {
            file: "agent".to_owned(),
            level: "ALL".to_owned(),
            component: "all".to_owned(),
            lines: 100,
        }
    }
}

/// `GET api/logs` response (mobile `data/model/LogResponse.kt`): the
/// dashboard has TWO documented spellings for the same payload, `lines` and
/// `logs` — either may be absent, so the read is tolerant (E1.4 rule).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct LogResponse {
    pub lines: Option<Vec<String>>,
    pub logs: Option<Vec<String>>,
}

impl LogResponse {
    /// The mobile VM's view list: `lines ?: logs ?: emptyList()`.
    pub fn lines_view(&self) -> Vec<String> {
        self.lines
            .clone()
            .or_else(|| self.logs.clone())
            .unwrap_or_default()
    }
}

#[derive(Debug, Serialize)]
struct PasswordLoginBody {
    provider: String,
    username: String,
    password: String,
    next: String,
}

/// reqwest-backed REST client with typed auth modes and the session-cookie
/// handle for one dashboard endpoint.
pub struct RestClient {
    endpoint: ServerEndpoint,
    mode: AuthMode,
    /// API-call client (mobile base timeouts).
    http: reqwest::Client,
    /// Probe/login/SPA client (mobile probe timeouts).
    short: reqwest::Client,
    /// Captured `hermes_session_at` family, name → value. The dashboard owns
    /// the cookie lifetime and rotates it via `Set-Cookie` on any response.
    session_cookies: Mutex<HashMap<&'static str, String>>,
}

impl RestClient {
    pub fn builder(endpoint: ServerEndpoint) -> RestClientBuilder {
        RestClientBuilder {
            endpoint,
            mode: None,
        }
    }

    pub fn endpoint(&self) -> &ServerEndpoint {
        &self.endpoint
    }

    pub fn auth_mode(&self) -> &AuthMode {
        &self.mode
    }

    /// Swap credentials after an explicit re-auth (e.g. a fresh token from
    /// [`RestClient::refresh_spa_token`], or a mode switch after re-probing).
    pub fn set_auth_mode(&mut self, mode: AuthMode) {
        self.mode = mode;
    }

    /// Value of the captured session cookie, strictest family member first.
    pub fn session_cookie(&self) -> Option<String> {
        self.session_cookie_pair().map(|(_, value)| value)
    }

    /// Set the bare-named session cookie (mobile
    /// `AuthManager.setSessionCookie` parity — for restoring a cookie a saved
    /// profile persisted); `None`/`clear_session_cookie` drops every family
    /// member (token-mode connect clears stale cookies, per mobile).
    pub fn set_session_cookie(&self, value: Option<&str>) {
        let mut jar = self.lock_jar();
        match value {
            Some(v) => {
                jar.insert(SESSION_COOKIE_NAME, v.to_owned());
            }
            None => {
                for name in SESSION_COOKIE_NAMES {
                    jar.remove(name);
                }
            }
        }
    }

    pub fn clear_session_cookie(&self) {
        self.set_session_cookie(None);
    }

    fn lock_jar(&self) -> std::sync::MutexGuard<'_, HashMap<&'static str, String>> {
        self.session_cookies
            .lock()
            .expect("session cookie mutex poisoned")
    }

    fn session_cookie_pair(&self) -> Option<(String, String)> {
        strictest_pair(&self.lock_jar())
    }

    fn make_client(timeout: Duration) -> Result<reqwest::Client, RestError> {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(timeout)
            .build()
            .map_err(|e| RestError::Connection {
                message: e.to_string(),
            })
    }

    /// Capture the session-cookie family from a response so later requests
    /// replay the freshest value (the dashboard rotates the access token by
    /// re-setting the cookie; mobile shared-jar parity).
    fn capture_session_cookies(&self, headers: &reqwest::header::HeaderMap) {
        let rotated = {
            let mut jar = self.lock_jar();
            let before = strictest_pair(&jar);
            for value in headers.get_all(reqwest::header::SET_COOKIE) {
                let Ok(raw) = std::str::from_utf8(value.as_bytes()) else {
                    continue;
                };
                let pair = raw.split(';').next().unwrap_or_default();
                let Some((name, rest)) = pair.split_once('=') else {
                    continue;
                };
                let Some(&name) = SESSION_COOKIE_NAMES.iter().find(|n| **n == name.trim()) else {
                    continue;
                };
                let value = rest.trim().to_owned();
                if value.is_empty() {
                    jar.remove(name);
                } else {
                    jar.insert(name, value);
                }
            }
            // Only a changed, non-empty replayable value is worth persisting.
            let after = strictest_pair(&jar);
            match after {
                Some(pair) if before.as_ref() != Some(&pair) => Some(pair.1),
                _ => None,
            }
        };
        if let (Some(value), AuthMode::Basic { .. }) = (rotated, &self.mode) {
            notify_session_rotated(&self.endpoint.to_string(), &value);
        }
    }

    /// Whether `url` is on the configured dashboard's origin (scheme, host,
    /// port). Session credentials and `Set-Cookie` capture are trusted ONLY
    /// for this origin (mobile GHSA-2h88-cr8p-qm6g / GHSA-jwpq-cqr7-4xf2: a
    /// third-party host must never receive or feed the dashboard session).
    fn is_dashboard_origin(&self, url: &url::Url) -> bool {
        url.origin() == self.endpoint.base_url().origin()
    }

    /// Stamp credentials per the active mode (mobile `restAuthInterceptor`):
    /// Bearer in token mode (blank token ⇒ nothing), session cookie in Basic
    /// mode, never both. Off-origin URLs get no credentials at all.
    fn stamp_auth(&self, req: reqwest::RequestBuilder, url: &url::Url) -> reqwest::RequestBuilder {
        if !self.is_dashboard_origin(url) {
            return req;
        }
        match &self.mode {
            AuthMode::Token { token } => {
                if token.is_empty() {
                    req
                } else {
                    req.header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"))
                }
            }
            AuthMode::Basic { .. } => match self.session_cookie_pair() {
                Some((name, value)) => {
                    req.header(reqwest::header::COOKIE, format!("{name}={value}"))
                }
                None => req,
            },
        }
    }

    async fn execute(
        &self,
        client: &reqwest::Client,
        method: reqwest::Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<reqwest::Response, RestError> {
        let url = self
            .endpoint
            .resolve(path)
            .map_err(|e| RestError::Endpoint {
                message: e.to_string(),
            })?;
        self.execute_url(client, method, url, body).await
    }

    /// Execute against a PRE-BUILT URL (query pairs included) — the
    /// `ServerEndpoint` base-path rule already applied by the caller.
    async fn execute_url(
        &self,
        client: &reqwest::Client,
        method: reqwest::Method,
        url: url::Url,
        body: Option<serde_json::Value>,
    ) -> Result<reqwest::Response, RestError> {
        let trusted = self.is_dashboard_origin(&url);
        let req = client.request(method, url.clone());
        let req = self.stamp_auth(req, &url);
        let req = match body {
            Some(b) => req.json(&b),
            None => req,
        };
        let response = req.send().await.map_err(|e| RestError::Connection {
            message: e.to_string(),
        })?;
        if trusted {
            self.capture_session_cookies(response.headers());
        }
        Ok(response)
    }

    /// Typed authenticated GET.
    pub async fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T, RestError> {
        let response = self
            .execute(&self.http, reqwest::Method::GET, path, None)
            .await?;
        finish_json(response).await
    }

    /// The dashboard logs tail (mobile `HermesApiService.getLogs`, card
    /// E1.4): `GET api/logs` with the file/lines/level/component filters —
    /// all four pairs sent, default values included. Decode is the
    /// tolerant `LogResponse` (either spelling, empty when absent).
    pub async fn get_logs(&self, filters: &LogFilters) -> Result<LogResponse, RestError> {
        let mut url = self
            .endpoint
            .resolve("api/logs")
            .map_err(|e| RestError::Endpoint {
                message: e.to_string(),
            })?;
        {
            // url-crate pair encoding: values must never travel raw.
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("file", filters.file.as_str());
            pairs.append_pair("lines", filters.lines.to_string().as_str());
            pairs.append_pair("level", filters.level.as_str());
            pairs.append_pair("component", filters.component.as_str());
        }
        let response = self
            .execute_url(&self.http, reqwest::Method::GET, url, None)
            .await?;
        finish_json(response).await
    }

    /// Typed authenticated POST.
    pub async fn post_json<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, RestError> {
        let value = serde_json::to_value(body).map_err(|e| RestError::Decode {
            message: e.to_string(),
        })?;
        let response = self
            .execute(&self.http, reqwest::Method::POST, path, Some(value))
            .await?;
        finish_json(response).await
    }

    /// URL for `path` + optional query pairs (cron/kanban REST, E2.1):
    /// pairs whose value is None are omitted (Retrofit null-query parity),
    /// everything present is url-crate pair-encoded.
    fn build_url(
        &self,
        path: &str,
        query: &[(&str, Option<String>)],
    ) -> Result<url::Url, RestError> {
        let mut url = self
            .endpoint
            .resolve(path)
            .map_err(|e| RestError::Endpoint {
                message: e.to_string(),
            })?;
        {
            let mut pairs = url.query_pairs_mut();
            for (name, value) in query {
                if let Some(v) = value {
                    pairs.append_pair(name, v);
                }
            }
        }
        Ok(url)
    }

    /// Serialize `body` (already a `serde_json::Value` payload) and execute on
    /// the API client; decodes the 2xx body as `T`. Non-2xx classification is
    /// [`classify_response`]: 401 → [`RestError::AuthExpired`], never retried.
    pub(crate) async fn request_json<T: DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
        query: &[(&str, Option<String>)],
        body: Option<serde_json::Value>,
    ) -> Result<T, RestError> {
        let url = self.build_url(path, query)?;
        let response = self.execute_url(&self.http, method, url, body).await?;
        finish_json(response).await
    }

    /// Like [`RestClient::request_json`] but for endpoints whose 2xx body
    /// carries no typed data (mobile `Response<Unit>` — the pause/resume/
    /// trigger/delete cron calls and the kanban comment POST): ANY 2xx is
    /// success and the body is never parsed (Retrofit Unit semantics).
    pub(crate) async fn request_unit(
        &self,
        method: reqwest::Method,
        path: &str,
        query: &[(&str, Option<String>)],
        body: Option<serde_json::Value>,
    ) -> Result<(), RestError> {
        let url = self.build_url(path, query)?;
        let response = self.execute_url(&self.http, method, url, body).await?;
        if !response.status().is_success() {
            return Err(classify_response(response).await);
        }
        Ok(())
    }

    /// Probe the dashboard and detect its auth requirement. Credential-free,
    /// short timeouts, never follows redirects (mobile
    /// `probeDashboardInternal`): `GET api/status` → (gate down) SPA token
    /// extraction / (gate up) `GET api/auth/providers` with a status-names
    /// fallback.
    pub async fn probe(&self) -> Result<ProbeResult, RestError> {
        let response = self
            .execute(&self.short, reqwest::Method::GET, "api/status", None)
            .await?;
        if !response.status().is_success() {
            let err = classify_response(response).await;
            // Mobile 34a588d7: a reverse proxy may gate `api/status` itself
            // with 401. The sign-in options are still readable, so a gate
            // answer with published providers is a gated dashboard.
            if matches!(err, RestError::AuthExpired { .. })
                && let Some(providers) = self.fetch_auth_providers().await.filter(|p| !p.is_empty())
            {
                return Ok(ProbeResult {
                    status: StatusInfo {
                        auth_required: true,
                        ..StatusInfo::default()
                    },
                    gate: Gate::Gated { providers },
                    browser_supported: false,
                });
            }
            return Err(err);
        }
        let text = read_body(response).await?;
        let status: StatusInfo = serde_json::from_str(&text).map_err(|e| RestError::Decode {
            message: e.to_string(),
        })?;

        if !status.auth_required {
            // Best-effort: any SPA-fetch failure only degrades the extracted
            // token; the probe itself still succeeds (mobile parity).
            let spa_token = self.refresh_spa_token().await.ok();
            return Ok(ProbeResult {
                gate: Gate::Open { spa_token },
                status,
                browser_supported: false,
            });
        }

        let providers = match self.fetch_auth_providers().await {
            Some(providers) => providers,
            None => providers_from_status_names(&status.auth_providers),
        };
        let browser_supported = status.auth_flows.iter().any(|f| f == "native_pkce");
        Ok(ProbeResult {
            gate: Gate::Gated { providers },
            status,
            browser_supported,
        })
    }

    async fn fetch_auth_providers(&self) -> Option<Vec<AuthProvider>> {
        let response = self
            .execute(
                &self.short,
                reqwest::Method::GET,
                "api/auth/providers",
                None,
            )
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        let text = read_body(response).await.ok()?;
        let body: ProvidersBody = serde_json::from_str(&text).ok()?;
        Some(
            body.providers
                .into_iter()
                .filter_map(provider_from_wire)
                .collect(),
        )
    }

    /// Explicit, single-shot re-extract of the dashboard's embedded session
    /// token (mobile `DashboardSessionTokenRefresher.fetch`: scan the SPA
    /// root, first 64 KB, for `__HERMES_SESSION_TOKEN__ = "…"`) for callers
    /// handling a stale token — surfaced as [`RestError::AuthExpired`] by
    /// [`RestClient::get_json`]/[`RestClient::post_json`]. The client itself
    /// NEVER retries a 401.
    pub async fn refresh_spa_token(&self) -> Result<String, RestError> {
        let url = self.endpoint.base_url().clone();
        let response = self
            .short
            .get(url)
            .send()
            .await
            .map_err(|e| RestError::Connection {
                message: e.to_string(),
            })?;
        if !response.status().is_success() {
            return Err(classify_response(response).await);
        }
        let text = read_body(response).await?;
        let window = text.get(..SPA_TOKEN_SCAN_BYTES).unwrap_or(&text);
        extract_spa_token(window)
            .map(ToOwned::to_owned)
            .ok_or_else(|| RestError::Decode {
                message: "no embedded session token in dashboard page".to_owned(),
            })
    }

    /// Gated login: `POST auth/password-login` with
    /// `{provider, username, password, next:""}` (mobile `AuthPayloads`);
    /// provider defaults to `basic`. On success the session cookie is captured
    /// from `Set-Cookie` and replayed on later calls.
    pub async fn login_basic(
        &self,
        username: &str,
        password: &str,
        provider: Option<&str>,
    ) -> Result<(), RestError> {
        if username.trim().is_empty() {
            return Err(RestError::Input {
                message: "username is required".to_owned(),
            });
        }
        if password.is_empty() {
            return Err(RestError::Input {
                message: "password is required".to_owned(),
            });
        }
        let body: serde_json::Value = serde_json::to_value(PasswordLoginBody {
            provider: provider.unwrap_or("basic").to_owned(),
            username: username.to_owned(),
            password: password.to_owned(),
            next: String::new(),
        })
        .map_err(|e| RestError::Decode {
            message: e.to_string(),
        })?;
        let response = self
            .execute(
                &self.short,
                reqwest::Method::POST,
                "auth/password-login",
                Some(body),
            )
            .await?;
        if !response.status().is_success() {
            return Err(classify_response(response).await);
        }
        Ok(())
    }
}

/// Typed auth client builder (mobile `ApiClient.buildRetrofit` parity).
#[derive(Debug, Clone)]
pub struct RestClientBuilder {
    endpoint: ServerEndpoint,
    mode: Option<AuthMode>,
}

impl RestClientBuilder {
    /// Defaults to [`AuthMode::Token`] with a blank token (no Authorization
    /// header goes out) — the right pre-probe default.
    pub fn auth_mode(mut self, mode: AuthMode) -> Self {
        self.mode = Some(mode);
        self
    }

    pub fn build(self) -> Result<RestClient, RestError> {
        let mode = self.mode.unwrap_or(AuthMode::Token {
            token: String::new(),
        });
        let http = RestClient::make_client(REST_TIMEOUT)?;
        let short = RestClient::make_client(PROBE_TIMEOUT)?;
        Ok(RestClient {
            endpoint: self.endpoint,
            mode,
            http,
            short,
            session_cookies: Mutex::new(HashMap::new()),
        })
    }
}

/// Extract the session token embedded in the dashboard SPA (mobile regex
/// `__HERMES_SESSION_TOKEN__\s*=\s*"([^"]+)"`). `None` when absent.
pub fn extract_spa_token(page: &str) -> Option<&str> {
    let pos = page.find(SPA_TOKEN_MARKER)? + SPA_TOKEN_MARKER.len();
    let rest = &page[pos..];
    let eq = rest.find('=')?;
    if !rest[..eq].chars().all(char::is_whitespace) {
        return None;
    }
    let after = rest[eq + 1..].trim_start();
    let after = after.strip_prefix('"')?;
    let end = after.find('"')?;
    let token = &after[..end];
    if token.is_empty() || token.contains(['\\', '\r', '\n']) {
        return None;
    }
    Some(token)
}

async fn read_body(response: reqwest::Response) -> Result<String, RestError> {
    response.text().await.map_err(|e| RestError::Connection {
        message: e.to_string(),
    })
}

fn detail_from(body: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    value
        .get("detail")
        .and_then(|d| d.as_str())
        .map(ToOwned::to_owned)
}

fn fallback_message(code: u16) -> &'static str {
    match code {
        400 => "Bad request",
        403 => "Forbidden",
        404 => "Not found",
        405 => "Method not allowed",
        408 => "Request timeout",
        409 => "Conflict",
        429 => "Too many requests",
        500..=599 => "Server error",
        _ => "Unexpected server response",
    }
}

/// Non-2xx classification (mobile `mapHttpError` parity with a typed
/// desktop-only redirect variant). 3xx → Redirect (never followed); 401 always
/// maps to `AuthExpired`.
async fn classify_response(response: reqwest::Response) -> RestError {
    if response.status().is_redirection() {
        let location = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|loc| response.url().join(loc).ok());
        return RestError::Redirect { location };
    }
    let code = response.status().as_u16();
    let body = read_body(response).await.unwrap_or_default();
    let message =
        detail_from(&body).unwrap_or_else(|| format!("HTTP {code}: {}", fallback_message(code)));
    if code == 401 {
        return RestError::AuthExpired { message };
    }
    RestError::Http { code, message }
}

async fn finish_json<T: DeserializeOwned>(response: reqwest::Response) -> Result<T, RestError> {
    if !response.status().is_success() {
        return Err(classify_response(response).await);
    }
    let text = read_body(response).await?;
    serde_json::from_str(&text).map_err(|e| RestError::Decode {
        message: e.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_spa_token_matches_mobile_regex_semantics() {
        let page = "<script>__HERMES_SESSION_TOKEN__ = \"tok-1.2+abc\";</script>";
        assert_eq!(extract_spa_token(page), Some("tok-1.2+abc"));
        // No whitespace at all before '='.
        assert_eq!(
            extract_spa_token("__HERMES_SESSION_TOKEN__=\"tok2\""),
            Some("tok2")
        );
        // Multiple newlines between marker and '='.
        assert_eq!(
            extract_spa_token("__HERMES_SESSION_TOKEN__\n\n=\n \"tok3\""),
            Some("tok3")
        );
        // Anything but whitespace between marker and '=' breaks the pattern.
        assert_eq!(extract_spa_token("__HERMES_SESSION_TOKEN__x=\"t\""), None);
        // Empty token is not a token.
        assert_eq!(extract_spa_token("__HERMES_SESSION_TOKEN__=\"\""), None);
        // Never re-match the marker inside a token body.
        assert_eq!(
            extract_spa_token("__HERMES_SESSION_TOKEN__=\"a\"x"),
            Some("a")
        );
        assert_eq!(extract_spa_token("nothing here"), None);
    }

    #[test]
    fn spa_scan_window_is_bounded_like_mobile() {
        // Beyond the 64 KB scan window (refresh_spa_token slices before
        // calling the extractor) a token is not found — documented mobile cap.
        let page = format!(
            "x{}{}=\"past-window\"",
            "x".repeat(70_000),
            SPA_TOKEN_MARKER
        );
        let window = page.get(..SPA_TOKEN_SCAN_BYTES).unwrap_or(&page);
        assert_eq!(extract_spa_token(window), None);
    }

    #[test]
    fn detail_extraction_prefers_fastapi_detail_and_falls_back() {
        assert_eq!(
            detail_from(r#"{"detail":"token invalid"}"#),
            Some("token invalid".to_owned())
        );
        assert_eq!(detail_from("not json"), None);
        assert_eq!(detail_from(r#"{"detail":["a","b"]}"#), None);
    }

    #[test]
    fn providers_from_status_names_filter_and_type() {
        let names = vec![
            "basic".to_owned(),
            "drain-secret".to_owned(),
            "oidc".to_owned(),
        ];
        let providers = providers_from_status_names(&names);
        assert_eq!(providers.len(), 2);
        assert_eq!(providers[0].name, "basic");
        assert!(providers[0].supports_password);
        assert_eq!(providers[1].name, "oidc");
        assert!(!providers[1].supports_password);
    }

    #[test]
    fn dashboard_origin_is_scheme_host_and_port() {
        let client = RestClient::builder(ServerEndpoint::parse("http://127.0.0.1:9119").unwrap())
            .build()
            .unwrap();
        let on = |raw: &str| client.is_dashboard_origin(&url::Url::parse(raw).unwrap());
        assert!(on("http://127.0.0.1:9119/api/status"));
        assert!(on("http://127.0.0.1:9119/other/path?q=1"));
        // Foreign host, other port, other scheme: never trusted.
        assert!(!on("http://evil.example:9119/api/status"));
        assert!(!on("http://127.0.0.1:9120/api/status"));
        assert!(!on("https://127.0.0.1:9119/api/status"));
        // Same host name with a different suffix is a different origin.
        assert!(!on("http://127.0.0.1.evil.example:9119/"));
    }

    #[tokio::test]
    async fn off_origin_request_gets_no_session_and_cannot_set_one() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let dashboard = MockServer::start().await;
        let foreign = MockServer::start().await;
        // The foreign host answers with a session-named cookie; it must not
        // be captured (GHSA-2h88-cr8p-qm6g: a third party feeding the jar).
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200)
                    .append_header("set-cookie", "hermes_session_at=attacker; Path=/"),
            )
            .mount(&foreign)
            .await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&dashboard)
            .await;

        let client = RestClient::builder(ServerEndpoint::parse(&dashboard.uri()).unwrap())
            .auth_mode(AuthMode::Basic {
                username: "u".to_owned(),
                password: "p".to_owned(),
            })
            .build()
            .unwrap();
        client.set_session_cookie(Some("genuine"));

        let foreign_url = url::Url::parse(&format!("{}/asset.png", foreign.uri())).unwrap();
        let response = client
            .execute_url(&client.http, reqwest::Method::GET, foreign_url, None)
            .await
            .unwrap();
        assert!(response.status().is_success());

        // The foreign request carried no Cookie (checked by the recorded request).
        let seen = foreign.received_requests().await.unwrap();
        assert_eq!(seen.len(), 1);
        assert!(!seen[0].headers.contains_key("cookie"));
        // And its Set-Cookie did not replace the genuine dashboard session.
        assert_eq!(client.session_cookie().as_deref(), Some("genuine"));

        // Same-origin traffic still carries and captures the session.
        let own_url = client.endpoint().resolve("api/x").unwrap();
        let _ = client
            .execute_url(&client.http, reqwest::Method::GET, own_url, None)
            .await;
        let own = dashboard.received_requests().await.unwrap();
        assert_eq!(own.len(), 1);
        assert_eq!(
            own[0].headers.get("cookie").map(|v| v.to_str().unwrap()),
            Some("hermes_session_at=genuine")
        );
    }

    #[tokio::test]
    async fn rotated_session_cookie_is_reported_once_per_change_in_basic_mode() {
        use std::sync::Mutex as StdMutex;
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        static SEEN: StdMutex<Vec<(String, String)>> = StdMutex::new(Vec::new());
        fn record(base_url: &str, cookie: &str) {
            SEEN.lock()
                .unwrap()
                .push((base_url.to_owned(), cookie.to_owned()));
        }
        set_session_rotation_hook(record);

        let dashboard = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200)
                    .append_header("set-cookie", "hermes_session_at=rotated-1; Path=/"),
            )
            .mount(&dashboard)
            .await;

        let client = RestClient::builder(ServerEndpoint::parse(&dashboard.uri()).unwrap())
            .auth_mode(AuthMode::Basic {
                username: "u".to_owned(),
                password: "p".to_owned(),
            })
            .build()
            .unwrap();
        client.set_session_cookie(Some("login-time"));
        let base = client.endpoint().to_string();
        let url = client.endpoint().resolve("api/x").unwrap();

        // First rotation is reported; the identical cookie on the next
        // response is not (no write storm on every request).
        for _ in 0..2 {
            let _ = client
                .execute_url(&client.http, reqwest::Method::GET, url.clone(), None)
                .await;
        }
        let seen: Vec<(String, String)> = SEEN
            .lock()
            .unwrap()
            .iter()
            .filter(|(b, _)| *b == base)
            .cloned()
            .collect();
        assert_eq!(seen, vec![(base, "rotated-1".to_owned())]);
    }
}
