//! Chat history persistence for the rusty-hermes desktop (card T9).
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

mod error;
mod known_hosts;
mod message;
mod paths;
mod profiles;
mod schema;
mod sessions;
mod ssh_tunnel;
mod store;

pub use error::StoreError;
pub use known_hosts::{
    HostKeyCheck, KNOWN_HOSTS_FILE, KnownHosts, load as load_known_hosts, save as save_known_hosts,
};
pub use message::{Message, Provenance, Role, ToolStatus, canonical_message_order};
pub use profiles::{ConnectionProfile, ProfileAuthMode, ProfileSecrets, ProfileStore, Profiles};
pub use schema::LATEST_VERSION;
pub use sessions::SessionRecord;
pub use ssh_tunnel::{SshAuth, SshTunnelConfig};
pub use store::{PageCursor, Store};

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
