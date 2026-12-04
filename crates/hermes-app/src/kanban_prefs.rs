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
    /// t_dbe4f8c9: the board the owner last switched to (`None` = never).
    pub last_board: Option<String>,
    /// t_dbe4f8c9: "Open Inbox instead of the last board" (off by default).
    pub open_inbox_on_launch: bool,
}

/// What the Kanban view shows at launch (t_dbe4f8c9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchView {
    /// The Inbox (the leftmost tab).
    Inbox,
    /// This board, selected.
    Board(String),
}

/// Pure launch rule (t_dbe4f8c9). The switch ON always gives the Inbox.
/// Otherwise the remembered board opens when it still exists and is not
/// hidden from the tab row. Anything else (no remembered board, archived,
/// removed or hidden) gives the Inbox. Never the alphabetical first board.
pub fn launch_view(prefs: &KanbanPrefs, known_slugs: &[String]) -> LaunchView {
    if prefs.open_inbox_on_launch {
        return LaunchView::Inbox;
    }
    match prefs.last_board.as_deref() {
        Some(slug)
            if known_slugs.iter().any(|known| known == slug)
                && !prefs.hidden_tabs.iter().any(|hidden| hidden == slug) =>
        {
            LaunchView::Board(slug.to_owned())
        }
        _ => LaunchView::Inbox,
    }
}

/// Read the Kanban prefs. A missing or unreadable file gives the defaults.
pub fn load(path: &Path) -> KanbanPrefs {
    chrome::load_from(path)
        .map(|saved| KanbanPrefs {
            inbox_boards: saved.kanban_inbox_boards,
            hidden_tabs: saved.kanban_hidden_tabs,
            last_board: saved.kanban_last_board,
            open_inbox_on_launch: saved.kanban_open_inbox_on_launch,
        })
        .unwrap_or_default()
}

/// Write the Kanban prefs, keeping every other field of the file. Atomic
/// (temp file + rename), like the shell's own save.
pub fn save(path: &Path, prefs: &KanbanPrefs) -> io::Result<()> {
    let mut saved = chrome::load_from(path).unwrap_or_default();
    saved.kanban_inbox_boards = prefs.inbox_boards.clone();
    saved.kanban_hidden_tabs = prefs.hidden_tabs.clone();
    saved.kanban_last_board = prefs.last_board.clone();
    saved.kanban_open_inbox_on_launch = prefs.open_inbox_on_launch;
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
    snapshot.kanban_last_board = on_disk.kanban_last_board.clone();
    snapshot.kanban_open_inbox_on_launch = on_disk.kanban_open_inbox_on_launch;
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
            last_board: Some("ops".into()),
            open_inbox_on_launch: true,
        };
        save(&path, &prefs).expect("save");
        assert_eq!(load(&path), prefs);
    }

    #[test]
    fn last_board_round_trips_through_the_store() {
        let path = temp_file("last-board");
        let prefs = KanbanPrefs {
            last_board: Some("rusty-hermes".into()),
            ..KanbanPrefs::default()
        };
        save(&path, &prefs).expect("save");
        assert_eq!(load(&path).last_board.as_deref(), Some("rusty-hermes"));
        assert!(!load(&path).open_inbox_on_launch, "the switch stays off");
    }

    #[test]
    fn a_window_file_without_the_new_fields_loads_with_the_defaults() {
        let path = temp_file("old-file");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"width":1100,"height":750,"kanbanHiddenTabs":["ops"]}"#,
        )
        .unwrap();
        let prefs = load(&path);
        assert_eq!(prefs.last_board, None);
        assert!(!prefs.open_inbox_on_launch);
        assert_eq!(prefs.hidden_tabs, vec!["ops".to_string()]);
    }

    #[test]
    fn launch_reopens_the_last_board_when_the_switch_is_off() {
        let prefs = KanbanPrefs {
            last_board: Some("ops".into()),
            ..KanbanPrefs::default()
        };
        assert_eq!(
            launch_view(&prefs, &slugs(&["desktop", "ops"])),
            LaunchView::Board("ops".into())
        );
    }

    #[test]
    fn launch_opens_the_inbox_when_the_board_is_missing_or_hidden() {
        let missing = KanbanPrefs {
            last_board: Some("gone".into()),
            ..KanbanPrefs::default()
        };
        assert_eq!(
            launch_view(&missing, &slugs(&["desktop", "ops"])),
            LaunchView::Inbox,
            "archived or removed board"
        );
        let hidden = KanbanPrefs {
            last_board: Some("ops".into()),
            hidden_tabs: vec!["ops".into()],
            ..KanbanPrefs::default()
        };
        assert_eq!(
            launch_view(&hidden, &slugs(&["desktop", "ops"])),
            LaunchView::Inbox,
            "hidden board"
        );
    }

    #[test]
    fn launch_never_falls_back_to_the_alphabetical_first_board() {
        let never_opened = KanbanPrefs::default();
        assert_eq!(
            launch_view(&never_opened, &slugs(&["aaa", "default"])),
            LaunchView::Inbox
        );
    }

    #[test]
    fn switch_on_always_opens_the_inbox() {
        let prefs = KanbanPrefs {
            last_board: Some("ops".into()),
            open_inbox_on_launch: true,
            ..KanbanPrefs::default()
        };
        assert_eq!(
            launch_view(&prefs, &slugs(&["desktop", "ops"])),
            LaunchView::Inbox
        );
    }

    #[test]
    fn switch_off_with_a_valid_board_reopens_it() {
        let prefs = KanbanPrefs {
            last_board: Some("desktop".into()),
            open_inbox_on_launch: false,
            ..KanbanPrefs::default()
        };
        assert_eq!(
            launch_view(&prefs, &slugs(&["desktop"])),
            LaunchView::Board("desktop".into())
        );
    }

    fn slugs(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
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
                ..KanbanPrefs::default()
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
