//! Default store location: `<XDG_CONFIG_HOME|$HOME/.config>/rusty-hermes/`
//! with POSIX-perm hardening (dir 0700, db file and sqlite sidecars 0600).
//! Decisions in docs/protocol-notes.md § Store.

use crate::error::StoreError;
use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// Application subdirectory under the XDG config root.
pub const APP_SUBDIR: &str = "rusty-hermes";
/// Chat-history database file inside [`APP_SUBDIR`]. Profiles (card T7) are
/// TOML siblings in the same directory — they never share this file.
pub const DB_FILE_NAME: &str = "chat.db";

/// Resolve the app config dir from explicit env values (testable twin of
/// [`default_db_path`]'s lookup). XDG spec: a set-but-non-absolute
/// `XDG_CONFIG_HOME` is ignored and `HOME/.config` is used instead.
pub fn resolve_config_dir(
    xdg_config_home: Option<&OsStr>,
    home: Option<&OsStr>,
) -> Result<PathBuf, StoreError> {
    let base: PathBuf = match xdg_config_home.filter(|v| Path::new(v).is_absolute()) {
        Some(xdg) => xdg.to_os_string().into(),
        None => {
            let home = home
                .map(PathBuf::from)
                .filter(|h| !h.as_os_str().is_empty())
                .ok_or(StoreError::NoConfigDir)?;
            home.join(".config")
        }
    };
    Ok(base.join(APP_SUBDIR))
}

/// Default chat-history db path from the process environment
/// (`XDG_CONFIG_HOME`, then `HOME/.config`).
pub fn default_db_path() -> Result<PathBuf, StoreError> {
    let xdg = std::env::var_os("XDG_CONFIG_HOME");
    let home = std::env::var_os("HOME");
    Ok(resolve_config_dir(xdg.as_deref(), home.as_deref())?.join(DB_FILE_NAME))
}

/// Create `dir` (including parents) with mode 0700 if absent. Existing dirs
/// are left untouched — the dir is shared with profile/config files (T7).
pub fn ensure_config_dir(dir: &Path) -> Result<(), StoreError> {
    if !dir.exists() {
        std::fs::create_dir_all(dir)?;
        set_mode(dir, 0o700)?;
    }
    Ok(())
}

/// Harden the live db file plus any sqlite sidecars to 0600. WAL/-shm files
/// the connection creates LATER are not covered here; on Linux the unix VFS
/// creates them with the db file's permissions and the 0700 parent dir is
/// the real access boundary regardless (AGENTS.md security posture).
pub fn harden_db_file_perms(db_path: &Path) -> Result<(), StoreError> {
    set_mode(db_path, 0o600)?;
    for suffix in ["-wal", "-shm"] {
        let sidecar = sidecar_path(db_path, suffix);
        if sidecar.exists() {
            set_mode(&sidecar, 0o600)?;
        }
    }
    Ok(())
}

fn sidecar_path(db_path: &Path, suffix: &str) -> PathBuf {
    let mut name = db_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    name.push_str(suffix);
    db_path.with_file_name(name)
}

fn set_mode(path: &Path, mode: u32) -> Result<(), StoreError> {
    let mut perms = std::fs::metadata(path)?.permissions();
    perms.set_mode(mode);
    std::fs::set_permissions(path, perms).map_err(StoreError::Io)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "hermes-store-paths-{}-{}-{tag}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn mode_of(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn xdg_home_takes_absolute_xdg_value() {
        let dir = resolve_config_dir(Some(OsStr::new("/xdg/cfg")), Some(OsStr::new("/home/u")));
        assert_eq!(dir.unwrap(), PathBuf::from("/xdg/cfg").join(APP_SUBDIR));
    }

    #[test]
    fn relative_or_empty_xdg_falls_back_to_home_dot_config() {
        let dir = resolve_config_dir(
            Some(OsStr::new("relative/cfg")),
            Some(OsStr::new("/home/u")),
        );
        assert_eq!(
            dir.unwrap(),
            PathBuf::from("/home/u/.config").join(APP_SUBDIR)
        );
        let dir = resolve_config_dir(Some(OsStr::new("")), Some(OsStr::new("/home/u")));
        assert_eq!(
            dir.unwrap(),
            PathBuf::from("/home/u/.config").join(APP_SUBDIR)
        );
    }

    #[test]
    fn missing_home_is_an_error() {
        assert!(matches!(
            resolve_config_dir(None, None),
            Err(StoreError::NoConfigDir)
        ));
        assert!(matches!(
            resolve_config_dir(None, Some(OsStr::new(""))),
            Err(StoreError::NoConfigDir)
        ));
    }

    #[test]
    fn ensure_config_dir_creates_with_0700_and_leaves_existing_alone() {
        let root = temp_dir("ensure");
        let dir = root.join("nested").join(APP_SUBDIR);
        ensure_config_dir(&dir).unwrap();
        assert_eq!(mode_of(&dir), 0o700);
        // Second call is a no-op; a pre-existing loose dir keeps its mode
        // (it belongs to the config domain, not the store).
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        ensure_config_dir(&dir).unwrap();
        assert_eq!(mode_of(&dir), 0o755);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn hardening_sets_0600_on_db_and_sidecars() {
        let root = temp_dir("harden");
        let db = root.join(DB_FILE_NAME);
        std::fs::write(&db, b"").unwrap();
        std::fs::write(root.join("chat.db-wal"), b"").unwrap();
        std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o666)).unwrap();
        harden_db_file_perms(&db).unwrap();
        assert_eq!(mode_of(&db), 0o600);
        assert_eq!(mode_of(&root.join("chat.db-wal")), 0o600);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
