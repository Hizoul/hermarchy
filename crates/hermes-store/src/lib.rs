//! Chat history persistence for the Hermarchy desktop (card T9).
//!
//! A column-for-column port of the mobile Room stack
//! (`ChatMessageEntity` + `ChatMessageDao` + `HermesDatabase`, v11) onto
//! rusqlite, plus a desktop-only `sessions` registry. Schema decisions,
//! migration policy and the not-ported list live in
//! `docs/protocol-notes.md` § Store — read them together with this crate.
//!
//! Storage contract:
//! - one rusqlite connection on exactly one dedicated thread; this handle is
//!   cheap to clone and can be called from any thread,
//! - WAL journal, `synchronous = NORMAL`, 5 s busy timeout,
//! - `PRAGMA user_version` migrations, refusing databases newer than this
//!   build instead of wiping them.

mod device_prefs;
mod error;
mod known_hosts;
mod message;
mod paths;
mod profile_lock;
mod profiles;
mod schema;
mod sessions;
mod ssh_tunnel;
mod store;
mod vault;

pub use device_prefs::{
    DEFAULT_AGENT_NAME, DEFAULT_PROFILE_ID, DEVICE_PREFS_FILE, DevicePrefs, MAX_AGENT_NAME_LENGTH,
    agent_key, default_agent_label,
};
pub use error::StoreError;
pub use known_hosts::{
    HostKeyCheck, KNOWN_HOSTS_FILE, KnownHosts, load as load_known_hosts, save as save_known_hosts,
};
pub use message::{Message, Provenance, Role, ToolStatus, canonical_message_order};
pub use profile_lock::{
    EnableError, HASH_ITERATIONS, LOCKOUT_MS, MAX_ATTEMPTS, MAX_PIN_LENGTH, MIN_PIN_LENGTH,
    PROFILE_LOCK_FILE, ProfileLock, ProfileLockPolicy, ProfileLockTarget, UnlockResult,
    is_valid_pin,
};
pub use profiles::{ConnectionProfile, ProfileAuthMode, ProfileSecrets, ProfileStore, Profiles};
pub use schema::LATEST_VERSION;
pub use sessions::SessionRecord;
pub use ssh_tunnel::{SshAuth, SshTunnelConfig};
pub use store::{PageCursor, Store};
pub use vault::{
    KEYRING_APPLICATION, KEYRING_PROFILE_ATTR, NewlineRejected, PasswordVault, SecretServiceVault,
    VaultError, VaultFuture, guard_secret,
};

#[cfg(test)]
mod tests {
    use super::*;

    /// Locks the public surface the future chat UI (T8) is built on.
    #[test]
    fn api_surface_is_reachable() {
        let open: fn(std::path::PathBuf) -> Result<Store, StoreError> = Store::open;
        let open_default: fn() -> Result<Store, StoreError> = Store::open_default;
        let order: fn(&str, &str) -> Option<i64> = canonical_message_order;
        assert_eq!(LATEST_VERSION, 1);
        let _ = (open, open_default, order);
    }
}
