//! SSH host-key trust store for tunnel connections (card t_b17d54ec, phase 2).
//!
//! Policy (docs/SSH-TUNNEL-PLAN.md § 1, Q1 owner-approved): trust on first use
//! only after the user confirmed the `SHA256:` fingerprint.
//! - [`KnownHosts::check`] returns `Match`, `Unknown(fp)` (prompt the user) or
//!   `Changed { expected }` (hard refuse — never auto-replaced).
//! - [`KnownHosts::accept_new`] refuses to overwrite an existing entry; a
//!   changed key can only be replaced by an explicit [`KnownHosts::forget`]
//!   followed by `accept_new`.
//!
//! File format: one entry per line, `[host]:port SHA256:<base64>`. Blank lines
//! and `#` comments are ignored. The file is written atomically (temp +
//! fsync + rename) at mode 0600. An unparsable file is refused, never wiped.

use crate::error::StoreError;
use crate::paths::ensure_config_dir;
use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

/// File name inside the config dir (separate from profiles and secrets).
pub const KNOWN_HOSTS_FILE: &str = "known_hosts";
const FP_PREFIX: &str = "SHA256:";
const FILE_LABEL: &str = KNOWN_HOSTS_FILE;

/// Result of comparing a presented host key against the trust store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyCheck {
    /// Stored fingerprint matches the presented one.
    Match,
    /// No entry for this host:port; the user must confirm `fingerprint`.
    Unknown { fingerprint: String },
    /// Entry exists but the presented key differs. Hard refuse.
    Changed { expected: String, presented: String },
}

/// In-memory host-key trust table keyed by `(host, port)`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KnownHosts {
    entries: BTreeMap<(String, u16), String>,
}

fn validate_host(host: &str) -> Result<(), StoreError> {
    if host.is_empty()
        || host
            .chars()
            .any(|c| c.is_whitespace() || c == '[' || c == ']')
    {
        return Err(StoreError::InvalidProfile(format!(
            "known_hosts: invalid host {host:?}"
        )));
    }
    Ok(())
}

fn validate_fingerprint(fp: &str) -> Result<(), StoreError> {
    let body = fp.strip_prefix(FP_PREFIX).unwrap_or("");
    let ok = !body.is_empty()
        && body
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/' || c == '=');
    if !ok {
        return Err(StoreError::InvalidProfile(format!(
            "known_hosts: fingerprint must look like SHA256:<base64>, got {fp:?}"
        )));
    }
    Ok(())
}

fn parse_line(line: &str) -> Result<((String, u16), String), String> {
    let mut parts = line.split_whitespace();
    let (Some(target), Some(fp), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err("expected `[host]:port SHA256:<fp>`".into());
    };
    let (host, port) = if let Some(rest) = target.strip_prefix('[') {
        let (h, p) = rest
            .split_once("]:")
            .ok_or_else(|| "bad bracketed host".to_string())?;
        (h, p)
    } else {
        target
            .rsplit_once(':')
            .ok_or_else(|| "missing :port".to_string())?
    };
    let port: u16 = port.parse().map_err(|_| "bad port".to_string())?;
    validate_host(host).map_err(|e| e.to_string())?;
    validate_fingerprint(fp).map_err(|e| e.to_string())?;
    Ok(((host.to_string(), port), fp.to_string()))
}

impl KnownHosts {
    /// Parse file contents. Any malformed non-comment line fails the whole
    /// parse so a corrupt trust file cannot silently weaken checks.
    pub fn parse(text: &str) -> Result<Self, StoreError> {
        let mut entries = BTreeMap::new();
        for (idx, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (key, fp) = parse_line(line).map_err(|msg| StoreError::ProfileFile {
                file: FILE_LABEL,
                message: format!("line {}: {msg}", idx + 1),
            })?;
            entries.insert(key, fp);
        }
        Ok(Self { entries })
    }

    /// Serialize to file contents, sorted by host then port.
    pub fn serialize(&self) -> String {
        let mut out = String::from("# rusty-hermes SSH host keys (SHA256 fingerprints)\n");
        for ((host, port), fp) in &self.entries {
            if host.contains(':') {
                out.push_str(&format!("[{host}]:{port} {fp}\n"));
            } else {
                out.push_str(&format!("{host}:{port} {fp}\n"));
            }
        }
        out
    }

    /// Compare a presented host key fingerprint against the trust table.
    pub fn check(&self, host: &str, port: u16, presented_fp: &str) -> HostKeyCheck {
        match self.entries.get(&(host.to_string(), port)) {
            None => HostKeyCheck::Unknown {
                fingerprint: presented_fp.to_string(),
            },
            Some(expected) if expected == presented_fp => HostKeyCheck::Match,
            Some(expected) => HostKeyCheck::Changed {
                expected: expected.clone(),
                presented: presented_fp.to_string(),
            },
        }
    }

    /// Record a user-confirmed fingerprint for a host that has no entry yet.
    /// Errors if an entry already exists (use [`Self::forget`] first).
    pub fn accept_new(&mut self, host: &str, port: u16, fp: &str) -> Result<(), StoreError> {
        validate_host(host)?;
        validate_fingerprint(fp)?;
        let key = (host.to_string(), port);
        if let Some(existing) = self.entries.get(&key) {
            return Err(StoreError::InvalidProfile(format!(
                "known_hosts: {host}:{port} already trusted with {existing}; \
                 forget it explicitly before accepting a new key"
            )));
        }
        self.entries.insert(key, fp.to_string());
        Ok(())
    }

    /// Explicit user action: drop the stored key for `host:port`.
    /// Returns whether an entry was removed.
    pub fn forget(&mut self, host: &str, port: u16) -> bool {
        self.entries.remove(&(host.to_string(), port)).is_some()
    }

    /// Stored fingerprint for `host:port`, if any.
    pub fn fingerprint(&self, host: &str, port: u16) -> Option<&str> {
        self.entries
            .get(&(host.to_string(), port))
            .map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Load the trust file at `path`. A missing file is an empty table; an
/// unreadable or malformed file is an error (never treated as empty).
pub fn load(path: &Path) -> Result<KnownHosts, StoreError> {
    if !path.exists() {
        return Ok(KnownHosts::default());
    }
    let text = std::fs::read_to_string(path).map_err(|e| StoreError::ProfileFile {
        file: FILE_LABEL,
        message: e.to_string(),
    })?;
    KnownHosts::parse(&text)
}

/// Atomically write the trust file at `path` with mode 0600.
pub fn save(path: &Path, hosts: &KnownHosts) -> Result<(), StoreError> {
    if let Some(dir) = path.parent() {
        ensure_config_dir(dir)?;
    }
    let tmp = path.with_extension("tmp");
    {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(hosts.serialize().as_bytes())?;
        f.sync_all()?;
    }
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FP: &str = "SHA256:AbCd+/ef0123=";
    const FP2: &str = "SHA256:ZZZ9876+/=";

    #[test]
    fn unknown_host_returns_fingerprint_to_confirm() {
        let kh = KnownHosts::default();
        assert_eq!(
            kh.check("jump", 22, FP),
            HostKeyCheck::Unknown {
                fingerprint: FP.into()
            }
        );
    }

    #[test]
    fn accept_then_match() {
        let mut kh = KnownHosts::default();
        kh.accept_new("jump", 22, FP).unwrap();
        assert_eq!(kh.check("jump", 22, FP), HostKeyCheck::Match);
    }

    #[test]
    fn changed_key_is_refused_and_never_overwritten() {
        let mut kh = KnownHosts::default();
        kh.accept_new("jump", 22, FP).unwrap();
        assert_eq!(
            kh.check("jump", 22, FP2),
            HostKeyCheck::Changed {
                expected: FP.into(),
                presented: FP2.into()
            }
        );
        assert!(kh.accept_new("jump", 22, FP2).is_err());
        assert_eq!(kh.fingerprint("jump", 22), Some(FP));
    }

    #[test]
    fn trust_is_per_host_and_port() {
        let mut kh = KnownHosts::default();
        kh.accept_new("jump", 22, FP).unwrap();
        assert!(matches!(
            kh.check("jump", 2222, FP),
            HostKeyCheck::Unknown { .. }
        ));
        assert!(matches!(
            kh.check("other", 22, FP),
            HostKeyCheck::Unknown { .. }
        ));
    }

    #[test]
    fn forget_returns_to_unknown() {
        let mut kh = KnownHosts::default();
        kh.accept_new("jump", 22, FP).unwrap();
        assert!(kh.forget("jump", 22));
        assert!(!kh.forget("jump", 22));
        assert!(matches!(
            kh.check("jump", 22, FP2),
            HostKeyCheck::Unknown { .. }
        ));
    }

    #[test]
    fn rejects_bad_fingerprint_and_host() {
        let mut kh = KnownHosts::default();
        assert!(kh.accept_new("jump", 22, "MD5:abc").is_err());
        assert!(kh.accept_new("jump", 22, "SHA256:").is_err());
        assert!(kh.accept_new("", 22, FP).is_err());
        assert!(kh.accept_new("a b", 22, FP).is_err());
        assert!(kh.is_empty());
    }

    #[test]
    fn serialize_parse_round_trip_including_ipv6() {
        let mut kh = KnownHosts::default();
        kh.accept_new("jump", 22, FP).unwrap();
        kh.accept_new("fe80::1", 2222, FP2).unwrap();
        let text = kh.serialize();
        assert!(text.contains("[fe80::1]:2222 SHA256:ZZZ9876+/="));
        let back = KnownHosts::parse(&text).unwrap();
        assert_eq!(back, kh);
    }

    #[test]
    fn malformed_line_refuses_whole_file() {
        let text = "jump:22 SHA256:AbC\nnot a line at all\n";
        assert!(KnownHosts::parse(text).is_err());
        assert!(KnownHosts::parse("jump:notaport SHA256:AbC").is_err());
    }

    #[test]
    fn comments_and_blanks_are_ignored() {
        let kh = KnownHosts::parse("# c\n\njump:22 SHA256:AbC\n").unwrap();
        assert_eq!(kh.len(), 1);
    }

    #[test]
    fn save_and_load_round_trip_is_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempdir();
        let path = dir.join(KNOWN_HOSTS_FILE);
        assert!(load(&path).unwrap().is_empty());
        let mut kh = KnownHosts::default();
        kh.accept_new("jump", 22, FP).unwrap();
        save(&path, &kh).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(load(&path).unwrap(), kh);
        std::fs::write(&path, "garbage line\n").unwrap();
        assert!(load(&path).is_err());
    }

    fn tempdir() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!(
            "kh-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }
}
