//! Q6 per-session composer drafts.
//!
//! Unsent composer text is kept per session id (`""` = the new-chat draft),
//! so switching sessions or screens and back restores it. Drafts persist in
//! `drafts.json` next to the chat store, so they survive a restart. The file
//! holds user-typed text only (no credentials), is written 0600 through an
//! atomic rename, and an unreadable file degrades to empty drafts.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// File name inside the app config directory.
pub const DRAFTS_FILE_NAME: &str = "drafts.json";

#[derive(Debug, Default)]
pub struct DraftStore {
    path: Option<PathBuf>,
    drafts: BTreeMap<String, String>,
}

impl DraftStore {
    /// Drafts that never touch the disk (smoke, screenshot and test runs).
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// Load drafts from `path`; a missing or corrupt file starts empty.
    pub fn load(path: PathBuf) -> Self {
        let drafts = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<BTreeMap<String, String>>(&text).ok())
            .unwrap_or_default();
        Self {
            path: Some(path),
            drafts,
        }
    }

    /// The draft for `key` (empty string when none).
    pub fn get(&self, key: &str) -> String {
        self.drafts.get(key).cloned().unwrap_or_default()
    }

    /// Store `text` as the draft for `key`; empty text removes the draft.
    /// Persistence failures are reported on stderr (never the text itself).
    pub fn set(&mut self, key: &str, text: &str) {
        if text.is_empty() {
            if self.drafts.remove(key).is_none() {
                return;
            }
        } else if self.drafts.get(key).map(String::as_str) == Some(text) {
            return;
        } else {
            self.drafts.insert(key.to_owned(), text.to_owned());
        }
        if let Some(path) = &self.path
            && let Err(err) = persist(path, &self.drafts)
        {
            eprintln!("draft save failed: {err}");
        }
    }
}

fn persist(path: &Path, drafts: &BTreeMap<String, String>) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let body = serde_json::to_string(drafts).map_err(std::io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(body.as_bytes())?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

/// Default drafts file: the chat store's config dir (`rusty-hermes/`), the
/// same XDG resolution as `hermes_store::paths` (not re-exported there).
pub fn default_drafts_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|h| !h.is_empty())
                .map(|h| PathBuf::from(h).join(".config"))
        })?;
    Some(base.join("rusty-hermes").join(DRAFTS_FILE_NAME))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("rusty-hermes-drafts-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join(DRAFTS_FILE_NAME)
    }

    #[test]
    fn drafts_are_kept_per_key_and_cleared_by_empty_text() {
        let mut store = DraftStore::in_memory();
        store.set("sess-a", "half a thought");
        store.set("", "new chat text");
        assert_eq!(store.get("sess-a"), "half a thought");
        assert_eq!(store.get(""), "new chat text");
        assert_eq!(store.get("sess-b"), "");
        store.set("sess-a", "");
        assert_eq!(store.get("sess-a"), "");
    }

    #[test]
    fn drafts_survive_a_restart_through_the_file() {
        let path = temp_path("restart");
        {
            let mut store = DraftStore::load(path.clone());
            store.set("sess-a", "keep me");
        }
        let reloaded = DraftStore::load(path.clone());
        assert_eq!(reloaded.get("sess-a"), "keep me");
        let mode = std::fs::metadata(&path).unwrap().permissions();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(mode.mode() & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn corrupt_file_degrades_to_empty_drafts() {
        let path = temp_path("corrupt");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{not json").unwrap();
        let store = DraftStore::load(path.clone());
        assert_eq!(store.get("anything"), "");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
