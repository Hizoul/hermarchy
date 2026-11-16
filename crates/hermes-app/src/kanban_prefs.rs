//! Kanban desktop settings (card t_beb2a1fe): the Inbox board picks and the
//! hidden tab boards, persisted in the app's `window.json` next to the other
//! app-local switches (see [`crate::chrome`]). Two independent settings:
//! hiding a tab board does not change what the Inbox reads, and the reverse.
//!
//! Qt-free. The Kanban bridge calls [`load`] at start and [`save`] on every
//! owner change. The shell keeps these fields when it rewrites the file (see
//! `ShellRust::save_state`).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::chrome::{self, SavedWindow};

/// What the owner chose on the Kanban screen, as stored.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KanbanPrefs {
    /// The Inbox board picks (`None` = every board, the default).
    pub inbox_boards: Option<Vec<String>>,
    /// The board slugs hidden from the tab row.
    pub hidden_tabs: Vec<String>,
}

/// Read the Kanban prefs. A missing or unreadable file gives the defaults.
pub fn load(path: &Path) -> KanbanPrefs {
    chrome::load_from(path)
        .map(|saved| KanbanPrefs {
            inbox_boards: saved.kanban_inbox_boards,
            hidden_tabs: saved.kanban_hidden_tabs,
        })
        .unwrap_or_default()
}

/// Write the Kanban prefs, keeping every other field of the file. Atomic
/// (temp file + rename), like the shell's own save.
pub fn save(path: &Path, prefs: &KanbanPrefs) -> io::Result<()> {
    let mut saved = chrome::load_from(path).unwrap_or_default();
    saved.kanban_inbox_boards = prefs.inbox_boards.clone();
    saved.kanban_hidden_tabs = prefs.hidden_tabs.clone();
    chrome::save_to(path, &saved)
}

/// Where the Kanban bridge reads and writes the prefs. The kanbansmoke run
/// uses a scratch file it empties first, so the owner's real `window.json`
/// is never touched by the smoke.
pub fn default_path(smoke: bool) -> Option<PathBuf> {
    if smoke {
        let dir = std::env::temp_dir().join("rusty-hermes-kanbansmoke");
        let path = dir.join(chrome::WINDOW_FILE_NAME);
        let _ = fs::remove_file(&path);
        return Some(path);
    }
    chrome::default_window_path()
}

/// The shell's `window.json` snapshot with the Kanban fields carried over
/// from `on_disk`. Pure, so the shell's save path is unit-tested.
pub fn carry_over(mut snapshot: SavedWindow, on_disk: &SavedWindow) -> SavedWindow {
    snapshot.kanban_inbox_boards = on_disk.kanban_inbox_boards.clone();
    snapshot.kanban_hidden_tabs = on_disk.kanban_hidden_tabs.clone();
    snapshot
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("rh-kanban-prefs-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir.join(chrome::WINDOW_FILE_NAME)
    }

    #[test]
    fn missing_file_gives_the_defaults() {
        let path = temp_file("missing");
        assert_eq!(load(&path), KanbanPrefs::default());
        assert_eq!(load(&path).inbox_boards, None, "Inbox reads every board");
        assert!(load(&path).hidden_tabs.is_empty(), "every tab shows");
    }

    #[test]
    fn save_then_load_restores_both_settings() {
        let path = temp_file("roundtrip");
        let prefs = KanbanPrefs {
            inbox_boards: Some(vec!["ops".into()]),
            hidden_tabs: vec!["desktop".into()],
        };
        save(&path, &prefs).expect("save");
        assert_eq!(load(&path), prefs);
    }

    #[test]
    fn saving_keeps_the_rest_of_the_window_file() {
        let path = temp_file("keeps-rest");
        let window = SavedWindow {
            zoom_percent: 125,
            screen: "kanban".into(),
            ..SavedWindow::default()
        };
        chrome::save_to(&path, &window).expect("seed window.json");
        save(
            &path,
            &KanbanPrefs {
                inbox_boards: None,
                hidden_tabs: vec!["ops".into()],
            },
        )
        .expect("save");
        let after = chrome::load_from(&path).expect("read back");
        assert_eq!(after.zoom_percent, 125);
        assert_eq!(after.screen, "kanban");
        assert_eq!(after.kanban_hidden_tabs, vec!["ops".to_string()]);
    }

    #[test]
    fn shell_snapshot_keeps_the_kanban_prefs_on_disk() {
        let on_disk = SavedWindow {
            kanban_inbox_boards: Some(vec!["home".into()]),
            kanban_hidden_tabs: vec!["ops".into()],
            ..SavedWindow::default()
        };
        let startup_copy = SavedWindow {
            zoom_percent: 150,
            ..SavedWindow::default()
        };
        let merged = carry_over(startup_copy, &on_disk);
        assert_eq!(merged.zoom_percent, 150, "the shell's own fields win");
        assert_eq!(merged.kanban_inbox_boards, Some(vec!["home".to_string()]));
        assert_eq!(merged.kanban_hidden_tabs, vec!["ops".to_string()]);
    }
}
