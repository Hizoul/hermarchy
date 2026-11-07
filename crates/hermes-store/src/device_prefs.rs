//! Device-local preferences (mobile v3.0.1 #1764 / #1747).
//!
//! - `active_profile`: the server-side Hermes profile THIS device is scoped to.
//!   The server's sticky active profile is shared by every client, so it is
//!   only a fallback for a device that never picked one (mobile
//!   `ActiveProfileSource.fetchActiveProfile`, commit 3e841c72).
//! - `agent_names`: a device-only label for the agent, one per connection +
//!   server profile. It never renames the server profile (mobile
//!   `AgentDisplayName`, commit 4434ebbc). Resolution: custom name → profile
//!   name → [`DEFAULT_AGENT_NAME`] for the default profile.
//!
//! Stored in `device.toml` (0600) in the config dir. Decisions in
//! docs/protocol-notes.md § Device-local profile state.

use crate::error::StoreError;
use crate::paths::ensure_config_dir;
use crate::profiles::{atomic_write, parse_doc, set_mode};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// Device prefs file inside the config dir.
pub const DEVICE_PREFS_FILE: &str = "device.toml";
/// Mobile `AgentDisplayName.DEFAULT_NAME`.
pub const DEFAULT_AGENT_NAME: &str = "Hermes";
/// Mobile `AgentDisplayName.MAX_LENGTH` (characters).
pub const MAX_AGENT_NAME_LENGTH: usize = 40;
/// Server profile name that means "the default profile" (mobile `DEFAULT_PROFILE_ID`).
pub const DEFAULT_PROFILE_ID: &str = "default";

const VERSION: u8 = 1;

#[derive(Debug, Default, Serialize, Deserialize)]
struct DeviceDoc {
    version: u8,
    /// connection profile id → server profile name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    active_profile: BTreeMap<String, String>,
    /// [`agent_key`] → custom agent name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    agent_names: BTreeMap<String, String>,
}

/// Device-local prefs store. Every mutation is an atomic 0600 write.
pub struct DevicePrefs {
    path: PathBuf,
    doc: Mutex<DeviceDoc>,
}

impl DevicePrefs {
    /// Open (creating the config dir if needed) the prefs in `dir`. A corrupt
    /// or too-new file is refused, never wiped.
    pub fn open(dir: &Path) -> Result<Self, StoreError> {
        ensure_config_dir(dir)?;
        let path = dir.join(DEVICE_PREFS_FILE);
        let doc = if path.exists() {
            let doc: DeviceDoc = parse_doc(&path, DEVICE_PREFS_FILE)?;
            if doc.version > VERSION {
                return Err(StoreError::ProfilesTooNew {
                    file: DEVICE_PREFS_FILE,
                    found: doc.version,
                    latest: VERSION,
                });
            }
            doc
        } else {
            DeviceDoc {
                version: VERSION,
                ..DeviceDoc::default()
            }
        };
        Ok(Self {
            path,
            doc: Mutex::new(doc),
        })
    }

    /// Open the prefs under the default app config dir.
    pub fn open_default() -> Result<Self, StoreError> {
        let dir = crate::paths::default_db_path()?
            .parent()
            .map(Path::to_path_buf)
            .ok_or(StoreError::NoConfigDir)?;
        Self::open(&dir)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, DeviceDoc> {
        self.doc.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn persist(&self, doc: &DeviceDoc) -> Result<(), StoreError> {
        let body = toml::to_string(doc).map_err(|e| StoreError::InvalidProfile(e.to_string()))?;
        atomic_write(&self.path, body.as_bytes())?;
        set_mode(&self.path, 0o600)
    }

    /// The server profile this device picked for `connection_profile_id`, if any.
    pub fn active_profile(&self, connection_profile_id: Option<&str>) -> Option<String> {
        let key = connection_key(connection_profile_id);
        self.lock().active_profile.get(&key).cloned()
    }

    /// Pick (or with `None`/blank, clear) the device-local active profile for a connection.
    pub fn set_active_profile(
        &self,
        connection_profile_id: Option<&str>,
        profile_name: Option<&str>,
    ) -> Result<(), StoreError> {
        let mut doc = self.lock();
        let mut next = DeviceDoc {
            version: VERSION,
            active_profile: doc.active_profile.clone(),
            agent_names: doc.agent_names.clone(),
        };
        let key = connection_key(connection_profile_id);
        match profile_name.map(str::trim).filter(|s| !s.is_empty()) {
            Some(name) => {
                next.active_profile.insert(key, name.to_owned());
            }
            None => {
                next.active_profile.remove(&key);
            }
        }
        self.persist(&next)?;
        *doc = next;
        Ok(())
    }

    /// The device-local custom agent name for one connection + profile, if set.
    pub fn custom_agent_name(
        &self,
        connection_profile_id: Option<&str>,
        profile_name: Option<&str>,
    ) -> Option<String> {
        let key = agent_key(connection_profile_id, profile_name);
        self.lock().agent_names.get(&key).cloned()
    }

    /// Set the device-local agent name (truncated to [`MAX_AGENT_NAME_LENGTH`]).
    /// A blank name removes it so the profile name shows again.
    pub fn set_agent_name(
        &self,
        connection_profile_id: Option<&str>,
        profile_name: Option<&str>,
        name: Option<&str>,
    ) -> Result<(), StoreError> {
        let key = agent_key(connection_profile_id, profile_name);
        let clean: String = name
            .unwrap_or("")
            .trim()
            .chars()
            .take(MAX_AGENT_NAME_LENGTH)
            .collect();
        let mut doc = self.lock();
        let mut next = DeviceDoc {
            version: VERSION,
            active_profile: doc.active_profile.clone(),
            agent_names: doc.agent_names.clone(),
        };
        if clean.is_empty() {
            next.agent_names.remove(&key);
        } else {
            next.agent_names.insert(key, clean);
        }
        self.persist(&next)?;
        *doc = next;
        Ok(())
    }

    /// Move a custom name to a new profile name after a server-side rename.
    pub fn rename_agent_name(
        &self,
        connection_profile_id: Option<&str>,
        old_profile_name: &str,
        new_profile_name: &str,
    ) -> Result<(), StoreError> {
        let Some(name) = self.custom_agent_name(connection_profile_id, Some(old_profile_name))
        else {
            return Ok(());
        };
        self.set_agent_name(connection_profile_id, Some(old_profile_name), None)?;
        self.set_agent_name(connection_profile_id, Some(new_profile_name), Some(&name))
    }

    /// The agent name to show for a connection + profile.
    pub fn resolved_agent_name(
        &self,
        connection_profile_id: Option<&str>,
        profile_name: Option<&str>,
    ) -> String {
        self.custom_agent_name(connection_profile_id, profile_name)
            .unwrap_or_else(|| default_agent_label(profile_name))
    }
}

/// Fallback label when no custom name is set: the profile name, or
/// [`DEFAULT_AGENT_NAME`] for the default / missing profile.
pub fn default_agent_label(profile_name: Option<&str>) -> String {
    let profile = profile_name.map(str::trim).unwrap_or("");
    if profile.is_empty() || profile == DEFAULT_PROFILE_ID {
        DEFAULT_AGENT_NAME.to_owned()
    } else {
        profile.to_owned()
    }
}

fn connection_key(connection_profile_id: Option<&str>) -> String {
    connection_profile_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_PROFILE_ID)
        .to_owned()
}

/// Length-prefixed key so ids containing the separator stay unambiguous
/// (mobile `AgentDisplayName.key`).
pub fn agent_key(connection_profile_id: Option<&str>, profile_name: Option<&str>) -> String {
    let conn = connection_key(connection_profile_id);
    let profile = profile_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_PROFILE_ID);
    format!("{}:{conn}|{profile}", conn.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "rh-device-prefs-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn active_profile_is_device_local_and_survives_reopen() {
        let dir = tmp_dir("active");
        let prefs = DevicePrefs::open(&dir).unwrap();
        assert_eq!(prefs.active_profile(Some("p-1")), None);
        prefs.set_active_profile(Some("p-1"), Some("work")).unwrap();
        prefs.set_active_profile(Some("p-2"), Some("home")).unwrap();
        drop(prefs);
        let reopened = DevicePrefs::open(&dir).unwrap();
        assert_eq!(
            reopened.active_profile(Some("p-1")).as_deref(),
            Some("work")
        );
        assert_eq!(
            reopened.active_profile(Some("p-2")).as_deref(),
            Some("home")
        );
        reopened.set_active_profile(Some("p-1"), None).unwrap();
        assert_eq!(reopened.active_profile(Some("p-1")), None);
    }

    #[test]
    fn agent_name_resolution_order() {
        let dir = tmp_dir("names");
        let prefs = DevicePrefs::open(&dir).unwrap();
        assert_eq!(prefs.resolved_agent_name(None, Some("default")), "Hermes");
        assert_eq!(prefs.resolved_agent_name(None, None), "Hermes");
        assert_eq!(prefs.resolved_agent_name(Some("p-1"), Some("work")), "work");
        prefs
            .set_agent_name(Some("p-1"), Some("work"), Some("  Ada  "))
            .unwrap();
        assert_eq!(prefs.resolved_agent_name(Some("p-1"), Some("work")), "Ada");
        // Other connection with the same profile name is unaffected.
        assert_eq!(prefs.resolved_agent_name(Some("p-2"), Some("work")), "work");
        prefs
            .set_agent_name(Some("p-1"), Some("work"), Some("   "))
            .unwrap();
        assert_eq!(prefs.resolved_agent_name(Some("p-1"), Some("work")), "work");
    }

    #[test]
    fn agent_name_is_truncated_and_renamed_with_profile() {
        let dir = tmp_dir("rename");
        let prefs = DevicePrefs::open(&dir).unwrap();
        let long: String = "x".repeat(MAX_AGENT_NAME_LENGTH + 10);
        prefs
            .set_agent_name(Some("p-1"), Some("old"), Some(&long))
            .unwrap();
        assert_eq!(
            prefs
                .custom_agent_name(Some("p-1"), Some("old"))
                .unwrap()
                .chars()
                .count(),
            MAX_AGENT_NAME_LENGTH
        );
        prefs.rename_agent_name(Some("p-1"), "old", "new").unwrap();
        assert_eq!(prefs.custom_agent_name(Some("p-1"), Some("old")), None);
        assert_eq!(
            prefs
                .custom_agent_name(Some("p-1"), Some("new"))
                .unwrap()
                .chars()
                .count(),
            MAX_AGENT_NAME_LENGTH
        );
    }

    #[test]
    fn agent_key_is_unambiguous() {
        assert_ne!(
            agent_key(Some("a|b"), Some("c")),
            agent_key(Some("a"), Some("b|c"))
        );
    }

    #[test]
    fn too_new_file_is_refused_not_wiped() {
        let dir = tmp_dir("toonew");
        std::fs::write(dir.join(DEVICE_PREFS_FILE), "version = 9\n").unwrap();
        assert!(DevicePrefs::open(&dir).is_err());
        assert!(dir.join(DEVICE_PREFS_FILE).exists());
    }
}
