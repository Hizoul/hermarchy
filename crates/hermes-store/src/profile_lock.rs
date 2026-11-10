//! Local, PIN-protected "lock to this profile" policy (mobile v3.0.1, #1643).
//!
//! Port of mobile `profilelock/ProfileLock.kt` + `ProfileLockStore.kt`
//! (commit 4c271e2e). Decisions (owner, option B; docs/protocol-notes.md
//! § Profile lock):
//! - the policy lives in `profile_lock.toml` (mode 0600) in the config dir,
//!   next to `profiles.toml` / `secrets.toml`;
//! - only the PBKDF2-HMAC-SHA256 hash and the random salt are stored, never
//!   the PIN; parameters match mobile: 120 000 iterations, 16-byte salt,
//!   256-bit output;
//! - 5 failed attempts start a 30 s cooldown, mobile's `MAX_ATTEMPTS` /
//!   `LOCKOUT_MS`;
//! - reads fail closed: an enabled-but-unreadable policy stays locked to
//!   no-one and no PIN can unlock it (recovery = delete the file by hand).
//!
//! The system-auth app lock (mobile #1622) is Android-only and not ported.

use crate::error::StoreError;
use crate::paths::ensure_config_dir;
use crate::profiles::{atomic_write, harden, parse_doc, set_mode};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

/// Policy file inside the config dir (sibling of `profiles.toml`).
pub const PROFILE_LOCK_FILE: &str = "profile_lock.toml";

/// Mobile `ProfileLock.MIN_PIN_LENGTH` / `MAX_PIN_LENGTH`.
pub const MIN_PIN_LENGTH: usize = 4;
pub const MAX_PIN_LENGTH: usize = 8;
/// Mobile `ProfileLock.MAX_ATTEMPTS`.
pub const MAX_ATTEMPTS: u32 = 5;
/// Mobile `ProfileLock.LOCKOUT_MS`.
pub const LOCKOUT_MS: u64 = 30_000;
/// Mobile `HASH_ITERATIONS`.
pub const HASH_ITERATIONS: u32 = 120_000;
/// Mobile salt length in bytes.
pub const SALT_LEN: usize = 16;
/// Mobile `HASH_BITS` (256) in bytes.
pub const HASH_LEN: usize = 32;

/// Schema version of `profile_lock.toml`.
const VERSION: u8 = 1;

/// The server-side Hermes profile a device is locked to, scoped to one local
/// connection profile (mobile `ProfileLockTarget`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileLockTarget {
    /// Local connection profile id; `None` = the default connection.
    pub connection_profile_id: Option<String>,
    /// Server-side Hermes profile name.
    pub profile_name: String,
}

/// Stored policy (in memory). `target` is `None` while `enabled` only when the
/// file is unreadable — the fail-closed state.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProfileLockPolicy {
    pub enabled: bool,
    pub target: Option<ProfileLockTarget>,
    pin_hash: Option<Vec<u8>>,
    pin_salt: Option<Vec<u8>>,
    pub failed_attempts: u32,
    pub lockout_until_ms: u64,
}

impl ProfileLockPolicy {
    /// Restricted policy that no PIN can unlock; recovery is deleting the file.
    pub fn unreadable() -> Self {
        Self {
            enabled: true,
            ..Self::default()
        }
    }

    /// Whether a PIN can be verified against this policy.
    pub fn can_verify(&self) -> bool {
        self.enabled
            && self.target.is_some()
            && self.pin_hash.as_ref().is_some_and(|h| !h.is_empty())
            && self.pin_salt.as_ref().is_some_and(|s| !s.is_empty())
    }
}

/// Result of [`ProfileLock::disable`] (mobile `ProfileUnlockResult`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnlockResult {
    Unlocked,
    WrongPin {
        attempts_left: u32,
    },
    CoolingDown {
        retry_at_ms: u64,
    },
    /// The policy could not be read or written; the lock stays on.
    Failed,
}

/// Why [`ProfileLock::enable`] refused.
#[derive(Debug)]
pub enum EnableError {
    /// PIN is not 4-8 ASCII digits.
    InvalidPin,
    /// Profile name is blank.
    InvalidTarget,
    /// A lock is already active; disable it first.
    AlreadyEnabled,
    /// The policy could not be read or written.
    Store(StoreError),
}

impl std::fmt::Display for EnableError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EnableError::InvalidPin => {
                write!(f, "PIN must be {MIN_PIN_LENGTH}-{MAX_PIN_LENGTH} digits")
            }
            EnableError::InvalidTarget => write!(f, "profile name must not be blank"),
            EnableError::AlreadyEnabled => write!(f, "profile lock is already enabled"),
            EnableError::Store(e) => write!(f, "{e}"),
        }
    }
}

/// True when `pin` is 4-8 ASCII digits (mobile `isValidPin`).
pub fn is_valid_pin(pin: &str) -> bool {
    (MIN_PIN_LENGTH..=MAX_PIN_LENGTH).contains(&pin.len())
        && pin.bytes().all(|b| b.is_ascii_digit())
}

/// Owner of the lock file. Mutations are serialized by an internal mutex and
/// every change is a checked, atomic write before it is reported as done.
pub struct ProfileLock {
    path: PathBuf,
    clock: fn() -> u64,
    guard: Mutex<()>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl ProfileLock {
    /// Open (creating the config dir if needed) the lock policy in `dir`.
    pub fn open(dir: &Path) -> Result<Self, StoreError> {
        ensure_config_dir(dir)?;
        Ok(Self::at(dir.join(PROFILE_LOCK_FILE), now_ms))
    }

    /// Open the policy under the default app config dir.
    pub fn open_default() -> Result<Self, StoreError> {
        let dir = crate::paths::default_db_path()?
            .parent()
            .map(Path::to_path_buf)
            .ok_or(StoreError::NoConfigDir)?;
        Self::open(&dir)
    }

    fn at(path: PathBuf, clock: fn() -> u64) -> Self {
        Self {
            path,
            clock,
            guard: Mutex::new(()),
        }
    }

    /// Path of the policy file (tests and diagnostics).
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.guard.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Read the current policy. A missing file means "not enabled"; a present
    /// but malformed or incomplete file fails closed to [`ProfileLockPolicy::unreadable`].
    pub fn read(&self) -> ProfileLockPolicy {
        let _g = self.lock();
        self.read_unlocked()
    }

    fn read_unlocked(&self) -> ProfileLockPolicy {
        if !self.path.exists() {
            return ProfileLockPolicy::default();
        }
        match parse_doc::<LockDoc>(&self.path, PROFILE_LOCK_FILE) {
            Ok(doc) => doc
                .into_policy()
                .unwrap_or_else(|_| ProfileLockPolicy::unreadable()),
            Err(_) => ProfileLockPolicy::unreadable(),
        }
    }

    /// Lock to `target`, hashing `pin` with a fresh salt. Refused when a lock
    /// is already active (mobile `enable` returns false in that case).
    pub fn enable(&self, target: ProfileLockTarget, pin: &str) -> Result<(), EnableError> {
        if target.profile_name.trim().is_empty() {
            return Err(EnableError::InvalidTarget);
        }
        if !is_valid_pin(pin) {
            return Err(EnableError::InvalidPin);
        }
        let _g = self.lock();
        if self.read_unlocked().enabled {
            return Err(EnableError::AlreadyEnabled);
        }
        let mut salt = vec![0u8; SALT_LEN];
        getrandom::fill(&mut salt).map_err(|e| EnableError::Store(StoreError::Io(e.into())))?;
        let hash = hash_pin(pin, &salt);
        let policy = ProfileLockPolicy {
            enabled: true,
            target: Some(target),
            pin_hash: Some(hash),
            pin_salt: Some(salt),
            failed_attempts: 0,
            lockout_until_ms: 0,
        };
        self.save_unlocked(&policy).map_err(EnableError::Store)
    }

    /// Turn the lock off when `pin` is correct. Counts failures and starts the
    /// cooldown after [`MAX_ATTEMPTS`] wrong PINs.
    pub fn disable(&self, pin: &str) -> UnlockResult {
        let _g = self.lock();
        let current = self.read_unlocked();
        if !current.enabled {
            return UnlockResult::Unlocked;
        }
        if !current.can_verify() {
            return UnlockResult::Failed;
        }
        let now = (self.clock)();
        if current.lockout_until_ms > now {
            return UnlockResult::CoolingDown {
                retry_at_ms: current.lockout_until_ms,
            };
        }
        let (Some(salt), Some(expected)) =
            (current.pin_salt.as_deref(), current.pin_hash.as_deref())
        else {
            return UnlockResult::Failed;
        };
        if constant_time_eq(expected, &hash_pin(pin, salt)) {
            return match self.save_unlocked(&ProfileLockPolicy::default()) {
                Ok(()) => UnlockResult::Unlocked,
                Err(_) => UnlockResult::Failed,
            };
        }

        let failures = current.failed_attempts + 1;
        let mut next = current.clone();
        if failures >= MAX_ATTEMPTS {
            next.failed_attempts = 0;
            next.lockout_until_ms = now + LOCKOUT_MS;
        } else {
            next.failed_attempts = failures;
            next.lockout_until_ms = 0;
        }
        if self.save_unlocked(&next).is_err() {
            return UnlockResult::Failed;
        }
        if next.lockout_until_ms > now {
            UnlockResult::CoolingDown {
                retry_at_ms: next.lockout_until_ms,
            }
        } else {
            UnlockResult::WrongPin {
                attempts_left: MAX_ATTEMPTS - failures,
            }
        }
    }

    /// Whether the active server-side profile may become `name` (mobile
    /// `allowsActiveProfile`).
    pub fn allows_active_profile(&self, name: Option<&str>) -> bool {
        let p = self.read();
        !p.enabled || matches!((name, p.target.as_ref()), (Some(n), Some(t)) if t.profile_name == n)
    }

    /// Whether the selected local connection may become `connection_profile_id`
    /// (mobile `allowsConnection`).
    pub fn allows_connection(&self, connection_profile_id: Option<&str>) -> bool {
        let p = self.read();
        if !p.enabled {
            return true;
        }
        let wanted = connection_profile_id
            .map(str::trim)
            .filter(|s| !s.is_empty());
        matches!(p.target.as_ref(), Some(t) if t.connection_profile_id.as_deref() == wanted)
    }

    fn save_unlocked(&self, policy: &ProfileLockPolicy) -> Result<(), StoreError> {
        let doc = LockDoc::from_policy(policy);
        let body = toml::to_string(&doc).map_err(|e| StoreError::InvalidProfile(e.to_string()))?;
        atomic_write(&self.path, body.as_bytes())?;
        if self.path.exists() {
            set_mode(&self.path, 0o600)?;
        }
        harden(&self.path)
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct LockDoc {
    version: u8,
    enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    connection_profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pin_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pin_salt: Option<String>,
    #[serde(default)]
    failed_attempts: u32,
    #[serde(default)]
    lockout_until_ms: u64,
}

impl LockDoc {
    fn from_policy(p: &ProfileLockPolicy) -> Self {
        let mut doc = LockDoc {
            version: VERSION,
            enabled: p.enabled,
            connection_profile_id: None,
            profile_name: None,
            pin_hash: None,
            pin_salt: None,
            failed_attempts: 0,
            lockout_until_ms: 0,
        };
        if p.enabled
            && let Some(t) = &p.target
        {
            doc.connection_profile_id = t.connection_profile_id.clone();
            doc.profile_name = Some(t.profile_name.clone());
            doc.pin_hash = p.pin_hash.as_deref().map(hex_encode);
            doc.pin_salt = p.pin_salt.as_deref().map(hex_encode);
            doc.failed_attempts = p.failed_attempts;
            doc.lockout_until_ms = p.lockout_until_ms;
        }
        doc
    }

    /// `Err` means the file is structurally unreadable → caller fails closed.
    fn into_policy(self) -> Result<ProfileLockPolicy, ()> {
        if self.version > VERSION {
            return Err(());
        }
        if !self.enabled {
            return Ok(ProfileLockPolicy::default());
        }
        let name = self
            .profile_name
            .filter(|n| !n.trim().is_empty())
            .ok_or(())?;
        let hash = self.pin_hash.as_deref().and_then(hex_decode).ok_or(())?;
        let salt = self.pin_salt.as_deref().and_then(hex_decode).ok_or(())?;
        if hash.is_empty() || salt.is_empty() {
            return Err(());
        }
        Ok(ProfileLockPolicy {
            enabled: true,
            target: Some(ProfileLockTarget {
                connection_profile_id: self.connection_profile_id.filter(|s| !s.trim().is_empty()),
                profile_name: name,
            }),
            pin_hash: Some(hash),
            pin_salt: Some(salt),
            failed_attempts: self.failed_attempts,
            lockout_until_ms: self.lockout_until_ms,
        })
    }
}

/// PBKDF2-HMAC-SHA256 with mobile's parameters.
fn hash_pin(pin: &str, salt: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; HASH_LEN];
    pbkdf2::pbkdf2_hmac::<sha2::Sha256>(pin.as_bytes(), salt, HASH_ITERATIONS, &mut out);
    out
}

/// Length-checked, data-independent comparison (mobile `MessageDigest.isEqual`).
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.is_ascii() {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NOW: AtomicU64 = AtomicU64::new(1_000_000);
    fn fake_clock() -> u64 {
        NOW.load(Ordering::SeqCst)
    }

    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "rh-profile-lock-{tag}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn lock_at(tag: &str) -> (ProfileLock, PathBuf) {
        let dir = tmp_dir(tag);
        let path = dir.join(PROFILE_LOCK_FILE);
        (ProfileLock::at(path, fake_clock), dir)
    }

    fn target() -> ProfileLockTarget {
        ProfileLockTarget {
            connection_profile_id: Some("p-abc".into()),
            profile_name: "work".into(),
        }
    }

    #[test]
    fn pin_validation_matches_mobile() {
        assert!(is_valid_pin("1234"));
        assert!(is_valid_pin("12345678"));
        assert!(!is_valid_pin("123"));
        assert!(!is_valid_pin("123456789"));
        assert!(!is_valid_pin("12a4"));
        assert!(!is_valid_pin(""));
    }

    #[test]
    fn missing_file_is_not_enabled() {
        let (lock, _d) = lock_at("missing");
        assert!(!lock.read().enabled);
        assert!(lock.allows_active_profile(Some("anything")));
    }

    #[test]
    fn enable_then_correct_pin_unlocks_and_file_has_no_plain_pin() {
        let (lock, _d) = lock_at("roundtrip");
        lock.enable(target(), "4821").unwrap();
        let text = std::fs::read_to_string(lock.path()).unwrap();
        assert!(
            !text.contains("4821"),
            "PIN must never be stored in plain form"
        );
        assert!(text.contains("pin_hash") && text.contains("pin_salt"));
        assert_eq!(lock.disable("4821"), UnlockResult::Unlocked);
        assert!(!lock.read().enabled);
    }

    #[test]
    fn enable_refuses_second_lock_and_bad_input() {
        let (lock, _d) = lock_at("refuse");
        assert!(matches!(
            lock.enable(target(), "12"),
            Err(EnableError::InvalidPin)
        ));
        let blank = ProfileLockTarget {
            connection_profile_id: None,
            profile_name: " ".into(),
        };
        assert!(matches!(
            lock.enable(blank, "1234"),
            Err(EnableError::InvalidTarget)
        ));
        lock.enable(target(), "1234").unwrap();
        assert!(matches!(
            lock.enable(target(), "1234"),
            Err(EnableError::AlreadyEnabled)
        ));
    }

    #[test]
    fn wrong_pins_count_down_then_cool_down_then_recover() {
        let (lock, _d) = lock_at("lockout");
        NOW.store(5_000_000, Ordering::SeqCst);
        lock.enable(target(), "1234").unwrap();
        assert_eq!(
            lock.disable("0000"),
            UnlockResult::WrongPin { attempts_left: 4 }
        );
        assert_eq!(
            lock.disable("0000"),
            UnlockResult::WrongPin { attempts_left: 3 }
        );
        assert_eq!(
            lock.disable("0000"),
            UnlockResult::WrongPin { attempts_left: 2 }
        );
        assert_eq!(
            lock.disable("0000"),
            UnlockResult::WrongPin { attempts_left: 1 }
        );
        assert_eq!(
            lock.disable("0000"),
            UnlockResult::CoolingDown {
                retry_at_ms: 5_000_000 + LOCKOUT_MS
            }
        );
        // Even the right PIN is refused during the cooldown.
        assert_eq!(
            lock.disable("1234"),
            UnlockResult::CoolingDown {
                retry_at_ms: 5_000_000 + LOCKOUT_MS
            }
        );
        NOW.store(5_000_000 + LOCKOUT_MS, Ordering::SeqCst);
        assert_eq!(lock.disable("1234"), UnlockResult::Unlocked);
        NOW.store(1_000_000, Ordering::SeqCst);
    }

    #[test]
    fn corrupt_file_fails_closed() {
        let (lock, _d) = lock_at("corrupt");
        std::fs::write(lock.path(), "enabled = true\nversion = 1\n").unwrap();
        let p = lock.read();
        assert!(p.enabled && p.target.is_none());
        assert_eq!(lock.disable("1234"), UnlockResult::Failed);
        assert!(!lock.allows_active_profile(Some("default")));
    }

    #[test]
    fn profile_and_connection_gates_follow_target() {
        let (lock, _d) = lock_at("gates");
        lock.enable(target(), "1234").unwrap();
        assert!(lock.allows_active_profile(Some("work")));
        assert!(!lock.allows_active_profile(Some("other")));
        assert!(!lock.allows_active_profile(None));
        assert!(lock.allows_connection(Some("p-abc")));
        assert!(!lock.allows_connection(Some("p-zzz")));
        assert!(!lock.allows_connection(None));
    }

    #[test]
    fn policy_file_is_0600() {
        use std::os::unix::fs::PermissionsExt;
        let (lock, _d) = lock_at("perms");
        lock.enable(target(), "1234").unwrap();
        let mode = std::fs::metadata(lock.path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn constant_time_eq_is_length_and_value_exact() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"ab", b"abc"));
    }
}
