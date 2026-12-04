//! Connection profiles + per-profile secrets (card T7).
//!
//! Storage policy (docs/ARCHITECTURE.md assumptions, decision recorded in
//! docs/protocol-notes.md § Secrets):
//! - non-secret profile fields live in `profiles.toml` (mode 0600, sibling of
//!   `chat.db`),
//! - secrets (session token / session cookie) live in a separate
//!   `secrets.toml` (mode 0600) keyed by profile id — POSIX perms instead of
//!   Android's EncryptedSharedPreferences, no OS-keyring dependency.
//! - `auth_mode` serializes to mobile's `wsAuthParam` wire values
//!   ("token" | "ticket") so the saved profile drives both REST stamping
//!   (Bearer vs session cookie) and the WS auth param the WS client needs.
//!
//! Writes are atomic (temp file + fsync + rename), files are re-hardened to
//! 0600 on every write and at open, and an unparsable or too-new file is
//! refused — never wiped (same stance as the chat.db migration policy).

use crate::error::StoreError;
use crate::paths::ensure_config_dir;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Non-secret profile file inside the config dir (T9 note: sibling of chat.db).
pub const PROFILES_FILE: &str = "profiles.toml";
/// Secret file inside the config dir (mode 0600 — the whole point of the split).
pub const SECRETS_FILE: &str = "secrets.toml";

/// Schema version of both TOML files. Desktop starts fresh at 1 (no mobile
/// migration history is inherited).
const VERSION: u8 = 1;

/// Mobile `wsAuthParam` wire value for token (Bearer) connections.
pub const AUTH_MODE_TOKEN: &str = "token";
/// Mobile `wsAuthParam` wire value for gated (session-cookie/ticket) connections.
pub const AUTH_MODE_TICKET: &str = "ticket";

/// How a saved connection authenticates (mobile `wsAuthParam`, typed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileAuthMode {
    /// Loopback / `--insecure` dashboard: Bearer session token, no cookie.
    Token,
    /// Gated dashboard: session cookie obtained via password login; the WS
    /// layer mints tickets from it (mobile `"ticket"`).
    Ticket,
}

impl ProfileAuthMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Token => AUTH_MODE_TOKEN,
            Self::Ticket => AUTH_MODE_TICKET,
        }
    }

    pub fn parse(s: &str) -> Result<Self, StoreError> {
        match s {
            AUTH_MODE_TOKEN => Ok(Self::Token),
            AUTH_MODE_TICKET => Ok(Self::Ticket),
            other => Err(StoreError::InvalidProfile(format!(
                "unknown auth_mode {other:?} (expected {AUTH_MODE_TOKEN:?} or {AUTH_MODE_TICKET:?})"
            ))),
        }
    }
}

impl Serialize for ProfileAuthMode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ProfileAuthMode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::parse(&s).map_err(serde::de::Error::custom)
    }
}

/// One saved dashboard connection (mobile `ConnectionProfile`, desktop
/// desktop-simplified: no legacy host-less baseUrl dance — host/port are
/// derived from the endpoint at save time and kept for display + WS building).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionProfile {
    /// Stable locally-generated id (`p-<hex>`); reused when the same
    /// base_url is connected again so the profile updates in place.
    pub id: String,
    /// Display name; the engine names new profiles `<host>:<port>`.
    pub name: String,
    /// Host part of the connected endpoint (display / WS building).
    pub host: String,
    /// Port part of the connected endpoint (display / WS building).
    pub port: u16,
    /// Canonical base URL (trailing slash) the profile was connected to.
    pub base_url: String,
    /// Auth mode chosen at connect time (mobile `wsAuthParam` semantics).
    pub auth_mode: ProfileAuthMode,
    /// Login username for gated (ticket-mode) profiles. Non-secret: it
    /// prefills the sign-in form and names the re-login. The password lives
    /// in the keyring ([`crate::vault`]), never in this file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// Set when no password is stored for this profile (the newline guard
    /// rejected it, or the keyring was unavailable). Expiry then asks for the
    /// password instead of re-logging in silently.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reprompt_on_expiry: bool,
}

/// Per-profile secrets (`secrets.toml`), mobile `EncryptedSharedPreferences`
/// parity: the session token (token mode) and the session cookie (gated mode).
///
/// The gated password is NOT here: it lives in the OS keyring
/// ([`crate::vault`]), keyed by profile id. The username is a profile field.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileSecrets {
    /// Bearer token for [`ProfileAuthMode::Token`] profiles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// Captured `hermes_session_at` value for [`ProfileAuthMode::Ticket`]
    /// profiles, replayed via `RestClient::set_session_cookie`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_cookie: Option<String>,
}

impl ProfileSecrets {
    /// Replace the credentials carried by `[auth_mode]` with what a connect
    /// produced. Token-mode connects clear any stale cookie (mobile parity:
    /// `AuthManager.setSessionCookie(null)`), gated connects write the cookie.
    pub fn from_auth(
        auth_mode: ProfileAuthMode,
        token: Option<String>,
        session_cookie: Option<String>,
    ) -> Self {
        match auth_mode {
            ProfileAuthMode::Token => Self {
                token,
                session_cookie: None,
            },
            ProfileAuthMode::Ticket => Self {
                token: None,
                session_cookie,
            },
        }
    }

    /// Fill from existing secrets, only replacing fields the connect result
    /// provides (used by refresh flows that carry one credential at a time).
    pub fn merged_with(&self, auth_mode: ProfileAuthMode, token: Option<String>) -> Self {
        let mut out = self.clone();
        if let Some(token) = token {
            out.token = Some(token);
            if auth_mode == ProfileAuthMode::Token {
                // Refreshed loopback token: the old cookie is dead for this
                // profile class (token mode never carries one).
                out.session_cookie = None;
            }
        }
        out
    }
}

/// Read-only view over the saved profiles (mobile `ServerStoreState` subset).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Profiles {
    /// Currently selected connection profile id, if any (last connected).
    pub selected_id: Option<String>,
    /// Default connection id: connected automatically on launch. Separate
    /// from `selected_id`; set and cleared explicitly by the user.
    pub default_id: Option<String>,
    /// Saved profiles in insertion order.
    pub profiles: Vec<ConnectionProfile>,
}

impl Profiles {
    pub fn by_id(&self, id: &str) -> Option<&ConnectionProfile> {
        self.profiles.iter().find(|p| p.id == id)
    }

    /// Profile connected to the exact canonical base URL (engine dedupe:
    /// reconnecting the same server updates its profile in place).
    pub fn by_base_url(&self, base_url: &str) -> Option<&ConnectionProfile> {
        self.profiles.iter().find(|p| p.base_url == base_url)
    }

    pub fn selected(&self) -> Option<&ConnectionProfile> {
        self.selected_id.as_deref().and_then(|id| self.by_id(id))
    }

    /// The default connection profile (auto-connected on launch), if set.
    pub fn default(&self) -> Option<&ConnectionProfile> {
        self.default_id.as_deref().and_then(|id| self.by_id(id))
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct ProfilesDoc {
    version: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    selected_id: Option<String>,
    /// Default connection (serde-default: files written before it existed load).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    profiles: Vec<ConnectionProfile>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SecretsDoc {
    version: u8,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    profiles: BTreeMap<String, ProfileSecrets>,
}

#[derive(Debug)]
struct Files {
    profiles: ProfilesDoc,
    secrets: SecretsDoc,
}

type OpenRegistry = Mutex<std::collections::HashMap<PathBuf, std::sync::Weak<Mutex<Files>>>>;

fn open_registry() -> &'static OpenRegistry {
    static REGISTRY: std::sync::OnceLock<OpenRegistry> = std::sync::OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// Mutable handle over the two TOML files. Cheap to clone (shares state);
/// a fresh [`ProfileStore::open`] is the "restart" path (state re-read from
/// disk). All read-modify-write cycles run under one lock.
#[derive(Clone)]
pub struct ProfileStore {
    dir: PathBuf,
    files: std::sync::Arc<Mutex<Files>>,
}

impl std::fmt::Debug for ProfileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProfileStore")
            .field("dir", &self.dir)
            .finish()
    }
}

impl ProfileStore {
    /// Open (creating files if missing) the profile store in `dir`.
    /// Existing loose permissions are re-hardened to 0600.
    pub fn open(dir: &Path) -> Result<Self, StoreError> {
        ensure_config_dir(dir)?;
        let profiles_path = dir.join(PROFILES_FILE);
        let secrets_path = dir.join(SECRETS_FILE);
        harden(&profiles_path)?;
        harden(&secrets_path)?;

        let profiles = if profiles_path.exists() {
            let doc: ProfilesDoc = parse_doc(&profiles_path, PROFILES_FILE)?;
            check_version(PROFILES_FILE, doc.version)?;
            doc
        } else {
            ProfilesDoc {
                version: VERSION,
                selected_id: None,
                default_id: None,
                profiles: Vec::new(),
            }
        };
        let secrets = if secrets_path.exists() {
            let doc: SecretsDoc = parse_doc(&secrets_path, SECRETS_FILE)?;
            check_version(SECRETS_FILE, doc.version)?;
            doc
        } else {
            SecretsDoc {
                version: VERSION,
                profiles: BTreeMap::new(),
            }
        };

        // Share the live in-memory state per directory: a second open while
        // one handle is alive must not persist a stale copy over newer data
        // (e.g. a session cookie rotated through the other handle).
        let key = dir.to_path_buf();
        let files = {
            let mut registry = open_registry().lock().expect("profile registry poisoned");
            registry.retain(|_, weak| weak.strong_count() > 0);
            match registry.get(&key).and_then(std::sync::Weak::upgrade) {
                Some(shared) => shared,
                None => {
                    let shared = std::sync::Arc::new(Mutex::new(Files { profiles, secrets }));
                    registry.insert(key, std::sync::Arc::downgrade(&shared));
                    shared
                }
            }
        };
        let store = Self {
            dir: dir.to_path_buf(),
            files,
        };
        // Persist the fresh empty docs so the files exist with 0600 from the
        // very first run (a missing-file read is tolerable, but writing the
        // files here makes the on-disk contract observable).
        store.persist(&store.lock_files())?;
        Ok(store)
    }

    /// Open the store in the default config location
    /// (`XDG_CONFIG_HOME` / `HOME/.config`, see `paths::resolve_config_dir`).
    pub fn open_default() -> Result<Self, StoreError> {
        let xdg = std::env::var_os("XDG_CONFIG_HOME");
        let home = std::env::var_os("HOME");
        Self::open_from_env(xdg.as_deref(), home.as_deref())
    }

    /// Testable twin of [`ProfileStore::open_default`]: resolves the config dir
    /// from explicit `XDG_CONFIG_HOME` / `HOME` values instead of the process env.
    fn open_from_env(
        xdg: Option<&std::ffi::OsStr>,
        home: Option<&std::ffi::OsStr>,
    ) -> Result<Self, StoreError> {
        let dir = crate::paths::resolve_config_dir(xdg, home)?;
        Self::open(&dir)
    }

    fn lock_files(&self) -> std::sync::MutexGuard<'_, Files> {
        self.files.lock().expect("profile store mutex poisoned")
    }

    /// Cheap snapshot of the current profiles + selection.
    pub fn snapshot(&self) -> Profiles {
        let files = self.lock_files();
        Profiles {
            selected_id: files.profiles.selected_id.clone(),
            default_id: files.profiles.default_id.clone(),
            profiles: files.profiles.profiles.clone(),
        }
    }

    /// Secrets for one profile id (`None` when the profile has none recorded).
    pub fn secrets_for(&self, id: &str) -> ProfileSecrets {
        self.lock_files()
            .secrets
            .profiles
            .get(id)
            .cloned()
            .unwrap_or_default()
    }

    /// Insert or update a profile by id (order preserved for updates),
    /// optionally replacing its secrets, then persist both files atomically.
    pub fn upsert(
        &self,
        profile: ConnectionProfile,
        secrets: Option<ProfileSecrets>,
    ) -> Result<(), StoreError> {
        validate(&profile)?;
        let mut files = self.lock_files();
        let id = profile.id.clone();
        match files.profiles.profiles.iter_mut().find(|p| p.id == id) {
            Some(existing) => *existing = profile,
            None => files.profiles.profiles.push(profile),
        }
        if let Some(secrets) = secrets {
            files.secrets.profiles.insert(id, secrets);
        }
        self.persist(&files)
    }

    /// Replace the session cookie of the Ticket-mode profile saved for
    /// `base_url`, when the dashboard rotated it. Returns `Ok(true)` when a
    /// value was written; unknown endpoints, token-mode profiles and an
    /// unchanged cookie are no-ops (`Ok(false)`).
    pub fn update_session_cookie(&self, base_url: &str, cookie: &str) -> Result<bool, StoreError> {
        let cookie = cookie.trim();
        if cookie.is_empty() {
            return Ok(false);
        }
        let mut files = self.lock_files();
        let Some(profile) = files
            .profiles
            .profiles
            .iter()
            .find(|p| p.base_url == base_url && p.auth_mode == ProfileAuthMode::Ticket)
            .map(|p| p.id.clone())
        else {
            return Ok(false);
        };
        let entry = files.secrets.profiles.entry(profile).or_default();
        if entry.session_cookie.as_deref() == Some(cookie) {
            return Ok(false);
        }
        entry.session_cookie = Some(cookie.to_owned());
        self.persist(&files)?;
        Ok(true)
    }

    /// Delete a profile and its secrets. Deleting the selected profile
    /// clears the selection, and deleting the default clears the default
    /// (nothing else is auto-selected or auto-promoted).
    pub fn delete(&self, id: &str) -> Result<(), StoreError> {
        let mut files = self.lock_files();
        files.profiles.profiles.retain(|p| p.id != id);
        files.secrets.profiles.remove(id);
        if files.profiles.selected_id.as_deref() == Some(id) {
            files.profiles.selected_id = None;
        }
        if files.profiles.default_id.as_deref() == Some(id) {
            files.profiles.default_id = None;
        }
        self.persist(&files)
    }

    /// Change the default connection (auto-connected on launch). `Some(id)`
    /// must exist; `None` clears it. Does not touch `selected_id`.
    pub fn set_default(&self, id: Option<&str>) -> Result<(), StoreError> {
        let mut files = self.lock_files();
        if let Some(id) = id
            && !files.profiles.profiles.iter().any(|p| p.id == id)
        {
            return Err(StoreError::InvalidProfile(format!(
                "cannot make unknown profile id {id:?} the default"
            )));
        }
        files.profiles.default_id = id.map(ToOwned::to_owned);
        self.persist(&files)
    }

    /// Change the selected profile. `Some(id)` must exist; `None` clears.
    pub fn set_selected(&self, id: Option<&str>) -> Result<(), StoreError> {
        let mut files = self.lock_files();
        if let Some(id) = id
            && !files.profiles.profiles.iter().any(|p| p.id == id)
        {
            return Err(StoreError::InvalidProfile(format!(
                "cannot select unknown profile id {id:?}"
            )));
        }
        files.profiles.selected_id = id.map(ToOwned::to_owned);
        self.persist(&files)
    }

    /// Atomically write both files from the given (already-locked) state.
    fn persist(&self, files: &Files) -> Result<(), StoreError> {
        let profiles_body =
            toml::to_string_pretty(&files.profiles).map_err(|e| StoreError::ProfileFile {
                file: PROFILES_FILE,
                message: e.to_string(),
            })?;
        let secrets_body =
            toml::to_string_pretty(&files.secrets).map_err(|e| StoreError::ProfileFile {
                file: SECRETS_FILE,
                message: e.to_string(),
            })?;
        atomic_write(&self.dir.join(PROFILES_FILE), profiles_body.as_bytes())?;
        atomic_write(&self.dir.join(SECRETS_FILE), secrets_body.as_bytes())?;
        Ok(())
    }

    /// Fresh unique profile id (`p-` + 16 hex chars from monotonic counter +
    /// time + pid).
    pub fn new_id() -> String {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::time::{SystemTime, UNIX_EPOCH};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        let pid = std::process::id() as u64;
        let mut mix = nanos
            ^ (pid << 32)
            ^ COUNTER
                .fetch_add(1, Ordering::Relaxed)
                .wrapping_mul(0x9E37_79B9_7F4A_7C15);
        // Cheap avalanche so successive same-nano calls differ visibly.
        mix ^= mix >> 33;
        mix = mix.wrapping_mul(0xff51_afd7_ed55_8ccd);
        mix ^= mix >> 33;
        format!("p-{mix:016x}")
    }

    /// Config dir backing this store (exposed for UI/status display).
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

/// Strict version gate: only the exact schema version this build knows is
/// accepted. Higher = too new (typed refusal), lower = corrupt/foreign.
fn check_version(file: &'static str, found: u8) -> Result<(), StoreError> {
    match found {
        VERSION => Ok(()),
        found if found > VERSION => Err(StoreError::ProfilesTooNew {
            file,
            found,
            latest: VERSION,
        }),
        found => Err(StoreError::ProfileFile {
            file,
            message: format!("version {found} is older than the supported version {VERSION}"),
        }),
    }
}

fn validate(profile: &ConnectionProfile) -> Result<(), StoreError> {
    if profile.id.trim().is_empty() {
        return Err(StoreError::InvalidProfile(
            "profile id must not be empty".into(),
        ));
    }
    if profile.name.trim().is_empty() {
        return Err(StoreError::InvalidProfile(
            "profile name must not be empty".into(),
        ));
    }
    if profile.base_url.trim().is_empty() {
        return Err(StoreError::InvalidProfile(
            "profile base_url must not be empty".into(),
        ));
    }
    if profile.host.trim().is_empty() {
        return Err(StoreError::InvalidProfile(
            "profile host must not be empty".into(),
        ));
    }
    if profile.port == 0 {
        return Err(StoreError::InvalidProfile(
            "profile port must be set".into(),
        ));
    }
    Ok(())
}

pub(crate) fn parse_doc<T: for<'de> Deserialize<'de>>(
    path: &Path,
    file: &'static str,
) -> Result<T, StoreError> {
    let text = std::fs::read_to_string(path).map_err(StoreError::Io)?;
    let doc: T = toml::from_str(&text).map_err(|e| StoreError::ProfileFile {
        file,
        message: e.to_string(),
    })?;
    Ok(doc)
}

/// Re-harden an existing file to 0600 at open time (repair loose perms).
pub(crate) fn harden(path: &Path) -> Result<(), StoreError> {
    if path.exists() {
        set_mode(path, 0o600)?;
    }
    Ok(())
}

pub(crate) fn set_mode(path: &Path, mode: u32) -> Result<(), StoreError> {
    let mut perms = std::fs::metadata(path)?.permissions();
    perms.set_mode(mode);
    std::fs::set_permissions(path, perms).map_err(StoreError::Io)
}

/// Atomic file write: temp file (0600, fsync) → rename over target → fsync dir.
pub(crate) fn atomic_write(path: &Path, body: &[u8]) -> Result<(), StoreError> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = path.with_extension("tmp-new");
    {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(body)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path).map_err(StoreError::Io)?;
    // Durability of the rename itself: best-effort directory fsync.
    if let Some(parent) = path.parent()
        && let Ok(dir) = std::fs::File::open(parent)
    {
        let _ = dir.sync_all();
    }
    Ok(())
}

#[cfg(test)]
mod open_default_tests {
    use super::ProfileStore;
    use std::ffi::OsStr;

    /// Regression: `open_default` once passed `None, None` to the path
    /// resolver, so every profile-backed screen reported "profile store
    /// unavailable". With a real HOME (and an empty XDG_CONFIG_HOME, as on
    /// the desktop session) the store must open under `HOME/.config`.
    #[test]
    fn open_from_env_uses_home_when_xdg_is_empty() {
        let home = std::env::temp_dir().join(format!(
            "hermes-profiles-home-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&home).unwrap();
        let store = ProfileStore::open_from_env(Some(OsStr::new("")), Some(home.as_os_str()));
        assert!(store.is_ok(), "open failed: {:?}", store.err());
        assert!(home.join(".config").join("hermarchy").is_dir());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn open_from_env_without_home_or_xdg_is_an_error() {
        assert!(ProfileStore::open_from_env(None, None).is_err());
    }
}

#[cfg(test)]
mod session_rotation_tests {
    use super::{ConnectionProfile, ProfileAuthMode, ProfileSecrets, ProfileStore};
    use std::path::PathBuf;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "hermes-rotation-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn profile(id: &str, base: &str, mode: ProfileAuthMode) -> ConnectionProfile {
        // Test base URLs are always `http://<host>:<port>/`.
        let authority = base.trim_start_matches("http://").trim_end_matches('/');
        let (host, port) = authority.rsplit_once(':').unwrap();
        ConnectionProfile {
            id: id.to_owned(),
            name: "t".to_owned(),
            host: host.to_owned(),
            port: port.parse().unwrap(),
            base_url: base.to_owned(),
            auth_mode: mode,
            username: None,
            reprompt_on_expiry: false,
        }
    }

    #[test]
    fn rotated_cookie_is_written_for_the_matching_gated_profile_only() {
        let d = dir("write");
        let store = ProfileStore::open(&d).unwrap();
        store
            .upsert(
                profile("p-gated", "http://10.0.0.2:9119/", ProfileAuthMode::Ticket),
                Some(ProfileSecrets {
                    token: None,
                    session_cookie: Some("login-time".to_owned()),
                }),
            )
            .unwrap();
        store
            .upsert(
                profile("p-token", "http://10.0.0.3:9119/", ProfileAuthMode::Token),
                Some(ProfileSecrets {
                    token: Some("bearer".to_owned()),
                    session_cookie: None,
                }),
            )
            .unwrap();

        // Unknown endpoint and token-mode profile: no-ops.
        assert!(
            !store
                .update_session_cookie("http://10.9.9.9:9119/", "x")
                .unwrap()
        );
        assert!(
            !store
                .update_session_cookie("http://10.0.0.3:9119/", "x")
                .unwrap()
        );
        // Matching gated profile: written once, then unchanged.
        assert!(
            store
                .update_session_cookie("http://10.0.0.2:9119/", "rotated")
                .unwrap()
        );
        assert!(
            !store
                .update_session_cookie("http://10.0.0.2:9119/", "rotated")
                .unwrap()
        );
        assert_eq!(
            store.secrets_for("p-gated").session_cookie.as_deref(),
            Some("rotated")
        );

        // Survives a restart (fresh open re-reads disk).
        drop(store);
        let reopened = ProfileStore::open(&d).unwrap();
        assert_eq!(
            reopened.secrets_for("p-gated").session_cookie.as_deref(),
            Some("rotated")
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn live_handles_share_state_so_a_stale_copy_cannot_clobber_a_rotation() {
        let d = dir("shared");
        let a = ProfileStore::open(&d).unwrap();
        a.upsert(
            profile("p-gated", "http://10.0.0.2:9119/", ProfileAuthMode::Ticket),
            Some(ProfileSecrets {
                token: None,
                session_cookie: Some("login-time".to_owned()),
            }),
        )
        .unwrap();
        // Second handle opened while the first is alive.
        let b = ProfileStore::open(&d).unwrap();
        assert!(
            b.update_session_cookie("http://10.0.0.2:9119/", "rotated")
                .unwrap()
        );
        // The first handle's later write must keep the rotated cookie.
        a.set_selected(Some("p-gated")).unwrap();
        assert_eq!(
            a.secrets_for("p-gated").session_cookie.as_deref(),
            Some("rotated")
        );
        drop((a, b));
        let _ = std::fs::remove_dir_all(&d);
    }
}
