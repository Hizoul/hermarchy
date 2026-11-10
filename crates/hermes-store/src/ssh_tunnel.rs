//! SSH tunnel transport config (card t_b17d54ec, phase 1).
//!
//! Model port of mobile `data/tunnel/SshTunnelConfig.kt` (upstream 01515c49).
//! Plan + decisions: `docs/ssh-tunnel-transport.md` (Q1–Q4 owner-approved defaults).
//!
//! Secrets policy: this struct carries NO secret material. Password and key
//! passphrase live in the OS keyring (Q2); the config only records *which*
//! credential to fetch ([`SshAuth::Password`] or [`SshAuth::PrivateKey`] with
//! the key *path*, never key bytes). `Debug` output is safe to log.

use crate::error::StoreError;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Default SSH server port.
pub const DEFAULT_SSH_PORT: u16 = 22;
/// Dashboard port as seen from the SSH server (mobile default).
pub const DEFAULT_REMOTE_PORT: u16 = 9119;
/// Dashboard host as seen from the SSH server (mobile default).
pub const DEFAULT_REMOTE_HOST: &str = "127.0.0.1";

/// How the tunnel authenticates to the SSH server (Q4: password + key).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum SshAuth {
    /// Password auth; the password itself is fetched from the keyring.
    Password,
    /// Private key auth. Only the key *path* is stored; an optional
    /// passphrase is fetched from the keyring.
    PrivateKey { key_path: PathBuf },
}

/// Non-secret tunnel description for one connection profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshTunnelConfig {
    /// SSH server host name or IP.
    pub ssh_host: String,
    /// SSH server port.
    #[serde(default = "default_ssh_port")]
    pub ssh_port: u16,
    /// SSH login user.
    pub username: String,
    /// Dashboard host as resolved on the SSH server (usually loopback).
    #[serde(default = "default_remote_host")]
    pub remote_host: String,
    /// Dashboard port on the SSH server.
    #[serde(default = "default_remote_port")]
    pub remote_port: u16,
    /// Authentication method.
    pub auth: SshAuth,
}

fn default_ssh_port() -> u16 {
    DEFAULT_SSH_PORT
}
fn default_remote_host() -> String {
    DEFAULT_REMOTE_HOST.to_string()
}
fn default_remote_port() -> u16 {
    DEFAULT_REMOTE_PORT
}

impl SshTunnelConfig {
    /// Build a config with mobile defaults for port/remote fields.
    pub fn new(ssh_host: &str, username: &str, auth: SshAuth) -> Self {
        Self {
            ssh_host: ssh_host.trim().to_string(),
            ssh_port: DEFAULT_SSH_PORT,
            username: username.trim().to_string(),
            remote_host: DEFAULT_REMOTE_HOST.to_string(),
            remote_port: DEFAULT_REMOTE_PORT,
            auth,
        }
    }

    /// Local validation before the config is saved or used. Rejects empty
    /// host/user, zero ports, whitespace in host names, and empty key paths.
    pub fn validate(&self) -> Result<(), StoreError> {
        let bad = |msg: &str| Err(StoreError::InvalidProfile(format!("ssh tunnel: {msg}")));
        if self.ssh_host.is_empty() || self.ssh_host.chars().any(char::is_whitespace) {
            return bad("ssh host must be a non-empty host name without spaces");
        }
        if self.remote_host.is_empty() || self.remote_host.chars().any(char::is_whitespace) {
            return bad("remote host must be a non-empty host name without spaces");
        }
        if self.username.is_empty() {
            return bad("username is required");
        }
        if self.ssh_port == 0 {
            return bad("ssh port must be 1-65535");
        }
        if self.remote_port == 0 {
            return bad("remote port must be 1-65535");
        }
        if let SshAuth::PrivateKey { key_path } = &self.auth
            && key_path.as_os_str().is_empty()
        {
            return bad("private key path is required");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key_auth() -> SshAuth {
        SshAuth::PrivateKey {
            key_path: PathBuf::from("/home/u/.ssh/id_ed25519"),
        }
    }

    #[test]
    fn new_applies_mobile_defaults() {
        let c = SshTunnelConfig::new(" jump.example ", " alice ", SshAuth::Password);
        assert_eq!(c.ssh_host, "jump.example");
        assert_eq!(c.username, "alice");
        assert_eq!(c.ssh_port, 22);
        assert_eq!(c.remote_host, "127.0.0.1");
        assert_eq!(c.remote_port, 9119);
        assert!(c.validate().is_ok());
    }

    #[test]
    fn toml_round_trip_keeps_key_path_not_material() {
        let c = SshTunnelConfig::new("jump", "alice", key_auth());
        let text = toml::to_string(&c).unwrap();
        assert!(text.contains("key_path"));
        let back: SshTunnelConfig = toml::from_str(&text).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn missing_optional_fields_take_defaults() {
        let text = "ssh_host = \"jump\"\nusername = \"alice\"\n[auth]\nmethod = \"password\"\n";
        let c: SshTunnelConfig = toml::from_str(text).unwrap();
        assert_eq!(c.ssh_port, 22);
        assert_eq!(c.remote_port, 9119);
        assert_eq!(c.remote_host, "127.0.0.1");
    }

    #[test]
    fn validate_rejects_bad_fields() {
        let ok = SshTunnelConfig::new("jump", "alice", SshAuth::Password);
        let mut c = ok.clone();
        c.ssh_host = "".into();
        assert!(c.validate().is_err());
        let mut c = ok.clone();
        c.ssh_host = "bad host".into();
        assert!(c.validate().is_err());
        let mut c = ok.clone();
        c.username = "".into();
        assert!(c.validate().is_err());
        let mut c = ok.clone();
        c.ssh_port = 0;
        assert!(c.validate().is_err());
        let mut c = ok.clone();
        c.remote_port = 0;
        assert!(c.validate().is_err());
        let c = SshTunnelConfig::new(
            "jump",
            "alice",
            SshAuth::PrivateKey {
                key_path: PathBuf::new(),
            },
        );
        assert!(c.validate().is_err());
    }
}
