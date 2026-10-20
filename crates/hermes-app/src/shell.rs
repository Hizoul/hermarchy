//! Shell bridge — the keyboard-first dispatcher of card T6.
//!
//! QML binds exactly ONE key sink: the root item's `Keys.onPressed` forwards
//! raw key events to [`qobject::Shell::handle_key`] (AGENTS.md: QML is dumb,
//! and nothing maps a key to an action outside the registry). The pure
//! matching lives in [`crate::shortcuts`]; this file owns the runtime state it
//! acts on: the current screen, the modal command palette (open flag, the
//! Rust-owned query buffer, filtered rows, selection index) and the composer
//! focus counter card T8 will observe.
//!
//! Deliberately a SEPARATE QObject from card T7's `App` (qobjects.rs) so both
//! bridges never textually interleave; they are declared side by side in
//! main.qml. Lifecycle effects travel as typed signals:
//! `composerFocusRequested` (T8), `quitRequested` and `selftestDone` — cxx has
//! no static C++ member bindings (traced: cxx-qt-lib's own "These are all
//! static…" helper-shim pattern), so QML answers the latter two with
//! `Qt.quit()` and the engine exits the application.

use core::pin::Pin;
use cxx_qt::CxxQtType;
use cxx_qt_lib::{QString, QStringList};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::shortcuts::{self, ActionId, KeyEvent};

/// Set by the QML replay driver's `finish_selftest` (also a watchdog no-op
/// guard); main.rs consumes the three statics after the event loop exits.
pub static SELFTEST_DONE: AtomicBool = AtomicBool::new(false);
pub static SELFTEST_FAILED: AtomicBool = AtomicBool::new(false);
pub static SELFTEST_REPORT: Mutex<String> = Mutex::new(String::new());

/// One key dispatch outcome over the pure runtime state.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    /// Keystroke consumed with no action this time (palette query edit).
    Consumed,
    /// An action to execute.
    Do(ActionId),
    /// Nothing claims the keystroke; it falls through to QML untouched.
    Pass,
}

/// Effects that must surface as typed Qt signals after an action ran (kept
/// out of the pure state so [`ShellRust`] stays unit-testable without Qt).
#[derive(Debug, PartialEq, Eq)]
enum Effect {
    ComposerFocus,
    /// E1.2: the session search field takes focus (sessions.focus_search).
    SearchFocus,
    /// E4.3: the analytics day window selected (trailing days).
    AnalyticsRange(i64),
    /// E4.4: the analytics page's model table advances to the next column.
    AnalyticsSortNext,
    /// E4.4: the analytics page's model table flips its direction.
    AnalyticsSortDirection,
    /// Q3: a kanban registry action for the kanban page (the name is the
    /// registry command, see shortcuts::kanban_command_name).
    Kanban(&'static str),
    /// Q5: a chat registry action for the transcript (see
    /// shortcuts::chat_command_name).
    Chat(&'static str),
    Quit,
}

/// The bridge definition for the shell's root QObject.
#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        /// A Qt Core UTF-16 string.
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qstringlist.h");
        /// A Qt Core list of strings (screen/command rows into QML).
        type QStringList = cxx_qt_lib::QStringList;
    }

    extern "RustQt" {
        /// Shell state + the single key dispatcher main.qml forwards to.
        #[qobject]
        #[qml_element]
        // ── shell state ──
        #[qproperty(QString, current_screen, cxx_name = "currentScreen", READ, NOTIFY = state_changed)]
        #[qproperty(QStringList, screen_ids, cxx_name = "screenIds", READ, NOTIFY = state_changed)]
        #[qproperty(QStringList, screen_labels, cxx_name = "screenLabels", READ, NOTIFY = state_changed)]
        // ── modal command palette ──
        #[qproperty(bool, palette_open, cxx_name = "paletteOpen", READ, NOTIFY = state_changed)]
        #[qproperty(QString, palette_query, cxx_name = "paletteQuery", READ, NOTIFY = state_changed)]
        #[qproperty(i32, palette_index, cxx_name = "paletteIndex", READ, NOTIFY = state_changed)]
        #[qproperty(QStringList, palette_ids, cxx_name = "paletteIds", READ, NOTIFY = state_changed)]
        #[qproperty(QStringList, palette_labels, cxx_name = "paletteLabels", READ, NOTIFY = state_changed)]
        #[qproperty(QStringList, palette_sequences, cxx_name = "paletteSequences", READ, NOTIFY = state_changed)]
        // ── composer focus (T8 observes the signal / counts the bumps) ──
        #[qproperty(i32, composer_focus_seq, cxx_name = "composerFocusSeq", READ, NOTIFY = state_changed)]
        // ── sessions search focus (E1.2 mirror of the composer counter) ──
        #[qproperty(i32, search_focus_seq, cxx_name = "searchFocusSeq", READ, NOTIFY = state_changed)]
        // ── offscreen selftest mode (the QML replay driver attaches on it) ──
        #[qproperty(bool, selftest, READ, NOTIFY = state_changed)]
        type Shell = super::ShellRust;

        /// Shared property-change notification for every property above.
        #[qsignal]
        #[cxx_name = "stateChanged"]
        fn state_changed(self: Pin<&mut Self>);

        /// `chat.focus_composer` executed — the active screen's composer
        /// should take focus (card T8 binds the actual field to this).
        #[qsignal]
        #[cxx_name = "composerFocusRequested"]
        fn composer_focus_requested(self: Pin<&mut Self>);

        /// `sessions.focus_search` executed — the session search field
        /// should take focus (E1.2 mirror of the composer signal).
        #[qsignal]
        #[cxx_name = "searchFocusRequested"]
        fn search_focus_requested(self: Pin<&mut Self>);

        /// An `analytics.range_*` action executed — the analytics page
        /// selects that trailing window (E4.3; QML forwards it to the
        /// analytics bridge's selectWindow).
        #[qsignal]
        #[cxx_name = "analyticsRangeRequested"]
        fn analytics_range_requested(self: Pin<&mut Self>, days: i32);

        /// `analytics.sort_next` executed — the analytics page advances the
        /// per-model table to its next column (E4.4; QML forwards it to the
        /// analytics bridge's cycleModelSort).
        #[qsignal]
        #[cxx_name = "analyticsSortNextRequested"]
        fn analytics_sort_next_requested(self: Pin<&mut Self>);

        /// `analytics.sort_direction` executed — the page flips the per-model
        /// table's direction (E4.4; forwarded to flipModelSortDirection).
        #[qsignal]
        #[cxx_name = "analyticsSortDirectionRequested"]
        fn analytics_sort_direction_requested(self: Pin<&mut Self>);

        /// Q3: a kanban registry action ran while the kanban screen is
        /// current. QML's kanban page executes the command (selection,
        /// drill-in, tabs, detail actions) through its bridge.
        #[qsignal]
        #[cxx_name = "kanbanCommandRequested"]
        fn kanban_command_requested(self: Pin<&mut Self>, command: &QString);

        /// Q5: a chat registry action ran while the chat screen is current.
        /// ChatScreen runs the command on the transcript (paging, jumping,
        /// copying the last agent message).
        #[qsignal]
        #[cxx_name = "chatCommandRequested"]
        fn chat_command_requested(self: Pin<&mut Self>, command: &QString);

        /// `app.quit` executed — QML forwards this to `Qt.quit()` (cxx has no
        /// static C++ member bindings; see the file comment for the trace).
        #[qsignal]
        #[cxx_name = "quitRequested"]
        fn quit_requested(self: Pin<&mut Self>);

        /// The offscreen replay driver wrote its verdict; QML forwards this
        /// to `Qt.quit()` so main.rs can consume the `SELFTEST_*` statics.
        #[qsignal]
        #[cxx_name = "selftestDone"]
        fn selftest_done(self: Pin<&mut Self>);

        /// THE key dispatch: one raw key event from main.qml's key sink.
        /// Returns true when the shell consumed the event (palette query
        /// edits always do; a matched action does; anything else falls
        /// through for Qt's native handling).
        #[qinvokable]
        #[cxx_name = "handleKey"]
        fn handle_key(self: Pin<&mut Self>, key: i32, mods: i32, text: &QString) -> bool;

        /// Rail/click path: runs the SAME registry action the keyboard would
        /// (`nav.<screen>`), so mouse and keyboard share one execution path.
        #[qinvokable]
        // QML method names are case-sensitive and cxx-qt does NOT auto-
        // camelCase (traced: cxx-qt-gen 0.10 Name rules — no auto_case by
        // default); the QML side calls this as navTo (NavRail.clicks).
        #[cxx_name = "navTo"]
        fn nav_to(self: Pin<&mut Self>, index: i32) -> bool;

        /// Selftest probe ONLY: which action would this key match right now,
        /// without executing anything (quit is verified by matching, never
        /// run — offscreen cannot simulate teardown)?
        #[qinvokable]
        #[cxx_name = "debugMatchAction"]
        fn debug_match_action(&self, key: i32, mods: i32, text: &QString) -> QString;

        /// Replay driver's verdict (Selftest.qml; never called in normal
        /// runs). First call wins — a late watchdog cannot overwrite it.
        #[qinvokable]
        #[cxx_name = "finishSelftest"]
        fn finish_selftest(self: Pin<&mut Self>, failed: bool, report: &QString);
    }
}

/// Rust state behind the `Shell` QObject. Property fields ARE the storage;
/// `filtered` is the pure mirror of the palette rows the invokables act on
/// (cxx-qt-lib's QStringList has no read API back into Rust — traced).
pub struct ShellRust {
    current_screen: QString,
    screen_ids: QStringList,
    screen_labels: QStringList,
    palette_open: bool,
    palette_query: QString,
    palette_index: i32,
    palette_ids: QStringList,
    palette_labels: QStringList,
    palette_sequences: QStringList,
    composer_focus_seq: i32,
    search_focus_seq: i32,
    selftest: bool,
    /// Filtered action ids behind `palette_ids` (registry order or fuzzy
    /// ranked); index arithmetic and commits resolve through these.
    filtered: Vec<&'static str>,
}

impl Default for ShellRust {
    fn default() -> Self {
        Self {
            // First registry screen is the landing screen.
            current_screen: QString::from(shortcuts::SCREENS[0].id),
            screen_ids: qsl(shortcuts::SCREENS.iter().map(|s| s.id)),
            screen_labels: qsl(shortcuts::SCREENS.iter().map(|s| s.label)),
            palette_open: false,
            palette_query: QString::default(),
            palette_index: 0,
            palette_ids: QStringList::default(),
            palette_labels: QStringList::default(),
            palette_sequences: QStringList::default(),
            composer_focus_seq: 0,
            search_focus_seq: 0,
            selftest: std::env::args().any(|arg| arg == "--selftest"),
            filtered: Vec::new(),
        }
    }
}

impl ShellRust {
    /// Recompute the palette rows for the current screen + query and clamp
    /// the selection into range (0 when the list is empty).
    fn refresh_palette(&mut self) {
        let screen = self.current_screen.to_string();
        let query = self.palette_query.to_string();
        let actions = shortcuts::fuzzy_filter(&screen, &query);
        self.filtered = actions.iter().map(|a| a.id).collect();
        self.palette_ids = qsl(actions.iter().map(|a| a.id));
        self.palette_labels = qsl(actions.iter().map(|a| a.label));
        self.palette_sequences = qsl(actions.iter().map(|a| a.sequence));
        let count = self.filtered.len() as i32;
        self.palette_index = if count == 0 {
            0
        } else {
            self.palette_index.clamp(0, count - 1)
        };
    }

    /// Open the palette: fresh query, selection at the first row, rows
    /// filtered for the screen it opened from.
    fn open_palette(&mut self) {
        self.palette_open = true;
        self.palette_query = QString::default();
        self.palette_index = 0;
        self.refresh_palette();
    }

    /// Close the palette and reset the query buffer. Rows go stale on
    /// purpose — `open_palette` filters anew from the screen it opens on.
    fn close_palette(&mut self) {
        self.palette_open = false;
        self.palette_query = QString::default();
        self.palette_index = 0;
    }

    /// Switch the current screen (a no-op re-selection emits nothing).
    fn set_screen(&mut self, screen: &'static str) {
        if self.current_screen.to_string() != screen {
            self.current_screen = QString::from(screen);
        }
    }

    /// Pure registry dispatch of one raw key event against the runtime
    /// state: modal palette edits first, then scoped action matching.
    fn key_step(&mut self, event: &KeyEvent) -> Step {
        if self.palette_open {
            // Modal palette: printable characters and Backspace edit the
            // Rust-owned query buffer BEFORE action matching (protocol-notes,
            // card T6) — so printing `?` never re-opens the palette.
            if shortcuts::is_edit_char(event) {
                let ch = event.text.chars().next().expect("single-char edit");
                let mut query = self.palette_query.to_string();
                query.push(ch);
                self.palette_query = QString::from(query.as_str());
                self.refresh_palette();
            } else if shortcuts::is_edit_backspace(event) {
                let mut query = self.palette_query.to_string();
                query.pop();
                self.palette_query = QString::from(query.as_str());
                self.refresh_palette();
            } else {
                return self.match_step(event);
            }
            return Step::Consumed;
        }
        self.match_step(event)
    }

    /// Scoped action match (no edits), used by both dispatch paths above.
    fn match_step(&mut self, event: &KeyEvent) -> Step {
        let screen = self.current_screen.to_string();
        let ctx = shortcuts::MatchCtx {
            palette_open: self.palette_open,
            current_screen: &screen,
        };
        match shortcuts::dispatch(&ctx, event) {
            Some(action) => Step::Do(action.action_id),
            None => Step::Pass,
        }
    }

    /// Execute an action against the pure state, returning the effects the
    /// bridge must signal. Palette commits close first and then execute the
    /// chosen action through this very recursion.
    fn execute_action(&mut self, id: ActionId) -> Vec<Effect> {
        match id {
            ActionId::NavChat => {
                self.set_screen(shortcuts::SCREENS[0].id);
                Vec::new()
            }
            ActionId::NavSessions => {
                self.set_screen(shortcuts::SCREENS[1].id);
                Vec::new()
            }
            ActionId::NavConnect => {
                self.set_screen(shortcuts::SCREENS[2].id);
                Vec::new()
            }
            ActionId::NavLogs => {
                self.set_screen(shortcuts::SCREENS[3].id);
                Vec::new()
            }
            ActionId::NavCron => {
                self.set_screen(shortcuts::SCREENS[4].id);
                Vec::new()
            }
            ActionId::NavKanban => {
                self.set_screen(shortcuts::SCREENS[5].id);
                Vec::new()
            }
            ActionId::NavSettings => {
                self.set_screen(shortcuts::SCREENS[6].id);
                Vec::new()
            }
            ActionId::NavAnalytics => {
                self.set_screen(shortcuts::SCREENS[7].id);
                Vec::new()
            }
            // E4.3: the day selector is a typed effect the analytics page
            // binds (the analytics engine lives on its own bridge).
            ActionId::AnalyticsRange7 => vec![Effect::AnalyticsRange(7)],
            ActionId::AnalyticsRange30 => vec![Effect::AnalyticsRange(30)],
            ActionId::AnalyticsRange90 => vec![Effect::AnalyticsRange(90)],
            ActionId::AnalyticsSortNext => vec![Effect::AnalyticsSortNext],
            ActionId::AnalyticsSortDirection => vec![Effect::AnalyticsSortDirection],
            ActionId::KanbanMoveLeft
            | ActionId::KanbanMoveRight
            | ActionId::KanbanMoveUp
            | ActionId::KanbanMoveDown
            | ActionId::KanbanFirst
            | ActionId::KanbanLast
            | ActionId::KanbanOpen
            | ActionId::KanbanClose
            | ActionId::KanbanRefresh
            | ActionId::KanbanTabPrev
            | ActionId::KanbanTabNext
            | ActionId::KanbanToggleColumn
            | ActionId::KanbanFocusAnswer
            | ActionId::KanbanSubmit
            | ActionId::KanbanTriage
            | ActionId::KanbanReady
            | ActionId::KanbanUnblock
            | ActionId::KanbanBlock
            | ActionId::KanbanComplete
            | ActionId::KanbanArchive => {
                // Registry-resolved: the page runs the named command.
                shortcuts::kanban_command_name(id)
                    .map(Effect::Kanban)
                    .into_iter()
                    .collect()
            }
            ActionId::ChatPageUp
            | ActionId::ChatPageDown
            | ActionId::ChatTop
            | ActionId::ChatBottom
            | ActionId::ChatCopyLastAgent => {
                // Q5: the chat transcript runs the named command.
                shortcuts::chat_command_name(id)
                    .map(Effect::Chat)
                    .into_iter()
                    .collect()
            }
            ActionId::FocusComposer => {
                self.composer_focus_seq += 1;
                vec![Effect::ComposerFocus]
            }
            ActionId::FocusSearch => {
                self.search_focus_seq += 1;
                vec![Effect::SearchFocus]
            }
            ActionId::OpenPalette => {
                self.open_palette();
                Vec::new()
            }
            ActionId::Quit => vec![Effect::Quit],
            ActionId::PaletteMoveUp => {
                // Floor at zero: selection can never go below the first row.
                self.palette_index = (self.palette_index - 1).max(0);
                Vec::new()
            }
            ActionId::PaletteMoveDown => {
                let count = self.filtered.len() as i32;
                if count > 0 {
                    self.palette_index = (self.palette_index + 1).min(count - 1);
                }
                Vec::new()
            }
            ActionId::PaletteCommit => {
                let index = self.palette_index as usize;
                if index >= self.filtered.len() {
                    // Empty / out-of-range: the key is still consumed,
                    // nothing runs.
                    return Vec::new();
                }
                // Registry ids inside `filtered` always resolve; be defensive.
                let Some(action) = shortcuts::action_by_id(self.filtered[index]) else {
                    return Vec::new();
                };
                // Consume the command first, then run what it means.
                self.close_palette();
                self.execute_action(action.action_id)
            }
            ActionId::PaletteCancel => {
                self.close_palette();
                Vec::new()
            }
        }
    }

    /// Match-only probe for the offscreen selftest: registry dispatch with
    /// zero execution (returned id string, or "" when nothing matches).
    fn debug_match(&self, key: i32, mods: i32, text: &str) -> &'static str {
        let screen = self.current_screen.to_string();
        let ctx = shortcuts::MatchCtx {
            palette_open: self.palette_open,
            current_screen: &screen,
        };
        let event = KeyEvent { key, mods, text };
        match shortcuts::dispatch(&ctx, &event) {
            Some(action) => action.id,
            None => "",
        }
    }

    /// Rail/click path: execute the SAME registry action the keyboard would
    /// (`nav.<screen id>`), sharing the execution path with `key_step`.
    fn nav_to(&mut self, index: i32) -> (bool, Vec<Effect>) {
        // Resolves through the registry; unknown rail indices are rejected.
        let action = shortcuts::SCREENS
            .get(index as usize)
            .and_then(|screen| shortcuts::action_by_id(&format!("nav.{}", screen.id)));
        let Some(action) = action else {
            return (false, Vec::new());
        };
        let effects = self.execute_action(action.action_id);
        (true, effects)
    }
}

fn qsl(items: impl IntoIterator<Item = &'static str>) -> QStringList {
    items.into_iter().map(QString::from).collect()
}

impl qobject::Shell {
    // ── invokables ───────────────────────────────────────────────────────

    pub fn handle_key(mut self: Pin<&mut Self>, key: i32, mods: i32, text: &QString) -> bool {
        let text = text.to_string();
        let event = KeyEvent {
            key,
            mods,
            text: &text,
        };

        let shell = self.as_mut().rust_mut().get_mut();
        match shell.key_step(&event) {
            Step::Pass => false,
            Step::Consumed => {
                self.as_mut().state_changed();
                true
            }
            Step::Do(id) => {
                let effects = shell.execute_action(id);
                self.as_mut().state_changed();
                self.emit_effects(effects);
                true
            }
        }
    }

    pub fn nav_to(mut self: Pin<&mut Self>, index: i32) -> bool {
        let (changed, effects) = self.as_mut().rust_mut().get_mut().nav_to(index);
        if !changed {
            return false;
        }
        self.as_mut().state_changed();
        self.emit_effects(effects);
        true
    }

    pub fn debug_match_action(&self, key: i32, mods: i32, text: &QString) -> QString {
        QString::from(self.rust().debug_match(key, mods, &text.to_string()))
    }

    pub fn finish_selftest(mut self: Pin<&mut Self>, failed: bool, report: &QString) {
        // First verdict wins — the watchdog may only finish an unfinished run.
        if SELFTEST_DONE.swap(true, Ordering::SeqCst) {
            return;
        }
        *SELFTEST_REPORT.lock().expect("selftest report poisoned") = report.to_string();
        SELFTEST_FAILED.store(failed, Ordering::SeqCst);
        if self.as_ref().rust().selftest {
            self.as_mut().selftest_done();
        }
    }

    // ── effect plumbing (GUI thread only) ────────────────────────────────

    /// Surface execution effects as their typed signals. (Rust-emitted
    /// signals; QML subscribes with `Connections` — see qobjects.rs and
    /// main.qml.)
    fn emit_effects(mut self: Pin<&mut Self>, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::ComposerFocus => self.as_mut().composer_focus_requested(),
                Effect::SearchFocus => self.as_mut().search_focus_requested(),
                Effect::AnalyticsRange(days) => {
                    self.as_mut().analytics_range_requested(days as i32)
                }
                Effect::AnalyticsSortNext => self.as_mut().analytics_sort_next_requested(),
                Effect::AnalyticsSortDirection => {
                    self.as_mut().analytics_sort_direction_requested()
                }
                Effect::Quit => self.as_mut().quit_requested(),
                Effect::Kanban(command) => self
                    .as_mut()
                    .kanban_command_requested(&QString::from(command)),
                Effect::Chat(command) => self
                    .as_mut()
                    .chat_command_requested(&QString::from(command)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(
        shell: &mut ShellRust,
        key: i32,
        mods: i32,
        text: &'static str,
    ) -> (Step, Vec<Effect>) {
        let step = shell.key_step(&KeyEvent { key, mods, text });
        let effects = match &step {
            Step::Do(id) => shell.execute_action(*id),
            _ => Vec::new(),
        };
        (step, effects)
    }

    /// Type a query one printable character at a time (ASCII only).
    fn driver_type(shell: &mut ShellRust, text: &str) {
        for ch in text.chars() {
            let code = shortcuts::qt::key_ascii(ch as u8);
            let (step, _) = press(shell, code, 0, safe_static(ch));
            assert_eq!(step, Step::Consumed, "typing every char must be consumed");
        }
    }

    /// Lift a char into a 'static str (test-only single chars).
    fn safe_static(ch: char) -> &'static str {
        match ch {
            'c' => "c",
            'o' => "o",
            'n' => "n",
            'z' => "z",
            other => unreachable!("test types only {other}"),
        }
    }

    fn ev(key: i32, mods: i32, text: &'static str) -> KeyEvent<'static> {
        KeyEvent { key, mods, text }
    }

    #[test]
    fn default_state_starts_on_the_first_screen() {
        let shell = ShellRust::default();
        assert_eq!(shell.current_screen.to_string(), "chat");
        assert!(!shell.palette_open);
        assert_eq!(shell.composer_focus_seq, 0);
        // The selftest flag mirrors argv, not the default (cargo test args
        // never carry --selftest).
        assert!(!shell.selftest);
    }

    #[test]
    fn open_lists_registry_order_and_resets() {
        let shell = shell_open();
        assert!(shell.palette_open);
        assert_eq!(shell.palette_query.to_string(), "");
        assert_eq!(shell.palette_index, 0);
        assert_eq!(
            shell.filtered,
            vec![
                "nav.chat",
                "nav.sessions",
                "nav.connect",
                "nav.logs",
                "nav.cron",
                "nav.kanban",
                "nav.settings",
                "nav.analytics",
                "chat.focus_composer",
                "app.open_palette",
                "app.quit",
                "chat.page_up",
                "chat.page_down",
                "chat.scroll_top",
                "chat.scroll_bottom",
                "chat.copy_last_agent"
            ]
        );
    }

    #[test]
    fn typing_edits_then_filters() {
        let mut shell = shell_open();
        let (step, _) = press(&mut shell, shortcuts::qt::key_ascii(b'N'), 0, "n");
        assert_eq!(step, Step::Consumed);
        assert_eq!(shell.palette_query.to_string(), "n");
        let (step, _) = press(&mut shell, shortcuts::qt::key_ascii(b'A'), 0, "a");
        assert_eq!(step, Step::Consumed);
        // "na" also fails on the Sessions screen (no 'a' follows an 'n').
        assert_eq!(
            shell.filtered,
            vec![
                "nav.chat",
                "nav.sessions",
                "nav.connect",
                "nav.logs",
                "nav.cron",
                "nav.kanban",
                "nav.settings",
                "nav.analytics",
                "app.open_palette",
                "chat.copy_last_agent",
                "chat.page_up",
                "chat.page_down",
                "chat.scroll_top",
                "chat.scroll_bottom"
            ]
        );
        // backspace pops exactly one character
        press(&mut shell, shortcuts::qt::KEY_BACKSPACE, 0, "");
        assert_eq!(shell.palette_query.to_string(), "n");
        assert_eq!(
            shell.filtered,
            vec![
                "nav.chat",
                "nav.sessions",
                "nav.connect",
                "nav.logs",
                "nav.cron",
                "nav.kanban",
                "nav.settings",
                "nav.analytics",
                "app.open_palette",
                "chat.page_up",
                "chat.page_down",
                "chat.scroll_top",
                "chat.scroll_bottom",
                "chat.copy_last_agent"
            ]
        );
    }

    #[test]
    fn question_mark_edits_the_buffer_instead_of_reopening() {
        let mut shell = shell_open();
        let (step, _) = press(&mut shell, shortcuts::qt::KEY_QUESTION, 0, "?");
        assert_eq!(step, Step::Consumed);
        assert!(shell.palette_open);
        assert_eq!(shell.palette_query.to_string(), "?");
    }

    #[test]
    fn commit_execuates_and_closes() {
        let mut shell = shell_open();
        // nav to the connect screen through the palette
        driver_type(&mut shell, "conn");
        assert_eq!(shell.filtered, vec!["nav.connect"]);
        let (step, effects) = press(&mut shell, shortcuts::qt::KEY_RETURN, 0, "\r");
        assert_eq!(step, Step::Do(ActionId::PaletteCommit));
        assert!(effects.is_empty());
        assert!(!shell.palette_open);
        assert_eq!(shell.palette_query.to_string(), "");
        assert_eq!(shell.current_screen.to_string(), "connect");
    }

    #[test]
    fn empty_list_commit_consumes_but_does_nothing() {
        let mut shell = shell_open();
        for _ in 0..3 {
            press(&mut shell, shortcuts::qt::key_ascii(b'Z'), 0, "z");
        }
        assert!(shell.filtered.is_empty());
        assert_eq!(shell.palette_index, 0);
        let (step, effects) = press(&mut shell, shortcuts::qt::KEY_RETURN, 0, "\r");
        assert_eq!(step, Step::Do(ActionId::PaletteCommit));
        assert!(effects.is_empty());
        assert!(
            shell.palette_open,
            "no-row Enter must not close the palette"
        );
    }

    #[test]
    fn move_keys_clamp_at_the_ends() {
        let mut shell = shell_open(); // 16 rows on the chat screen (E4.3 table)
        for _ in 0..16 {
            press(&mut shell, shortcuts::qt::KEY_DOWN, 0, "");
        }
        assert_eq!(shell.palette_index, 15);
        for _ in 0..16 {
            press(&mut shell, shortcuts::qt::KEY_UP, 0, "");
        }
        assert_eq!(shell.palette_index, 0);
    }

    #[test]
    fn navigation_is_blocked_while_the_palette_is_open() {
        let mut shell = shell_open();
        let one = shortcuts::qt::key_ascii(b'1');
        let ctrl = shortcuts::qt::MOD_CTRL;
        // Ctrl+1 matches nothing inside the palette…
        assert_eq!(
            shell.key_step(&ev(one, ctrl, "1")),
            Step::Pass,
            "nav shortcuts must not fire over the palette"
        );
        // …but plain typing still edits, and quit stays reachable.
        assert_eq!(press(&mut shell, one, 0, "1").0, Step::Consumed);
        assert_eq!(
            shell.key_step(&ev(shortcuts::qt::key_ascii(b'Q'), ctrl, "q")),
            Step::Do(ActionId::Quit)
        );
    }

    #[test]
    fn focus_composer_is_chat_scoped_and_signals() {
        let mut shell = ShellRust::default();
        let l = shortcuts::qt::key_ascii(b'L');
        let ctrl = shortcuts::qt::MOD_CTRL;
        let (step, effects) = press(&mut shell, l, ctrl, "l");
        assert_eq!(step, Step::Do(ActionId::FocusComposer));
        assert_eq!(effects, vec![Effect::ComposerFocus]);
        assert_eq!(shell.composer_focus_seq, 1);
        // Screen-scoped: the same key no longer matches off the chat screen.
        shell.set_screen(shortcuts::SCREENS[1].id);
        assert_eq!(shell.key_step(&ev(l, ctrl, "l")), Step::Pass);
        assert_eq!(shell.composer_focus_seq, 1, "no silent bumps off-screen");
    }

    #[test]
    fn analytics_day_selector_is_screen_scoped_and_emits_the_window() {
        let mut shell = ShellRust::default(); // palette closed
        // Ctrl+8 is nav.analytics (index 7) and moves the shell there.
        let (moved, _) = shell.nav_to(7);
        assert!(moved);
        assert_eq!(shell.current_screen.to_string(), "analytics");
        // Alt+2 selects the 30-day window while the analytics page is up.
        let (step, effects) = press(
            &mut shell,
            shortcuts::qt::key_ascii(b'2'),
            shortcuts::qt::MOD_ALT,
            "",
        );
        assert!(matches!(step, Step::Do(ActionId::AnalyticsRange30)));
        assert_eq!(effects, vec![Effect::AnalyticsRange(30)]);
        // Off the analytics screen the same key is unbound.
        shell.set_screen(shortcuts::SCREENS[0].id);
        let (step, _) = press(
            &mut shell,
            shortcuts::qt::key_ascii(b'2'),
            shortcuts::qt::MOD_ALT,
            "",
        );
        assert_eq!(step, Step::Pass);
    }

    #[test]
    fn analytics_table_sort_keys_are_screen_scoped_and_emit_signals() {
        let mut shell = ShellRust::default();
        assert!(shell.nav_to(7).0);
        let (step, effects) = press(
            &mut shell,
            shortcuts::qt::key_ascii(b'S'),
            shortcuts::qt::MOD_ALT,
            "",
        );
        assert_eq!(step, Step::Do(ActionId::AnalyticsSortNext));
        assert_eq!(effects, vec![Effect::AnalyticsSortNext]);
        let (step, effects) = press(
            &mut shell,
            shortcuts::qt::key_ascii(b'D'),
            shortcuts::qt::MOD_ALT,
            "",
        );
        assert_eq!(step, Step::Do(ActionId::AnalyticsSortDirection));
        assert_eq!(effects, vec![Effect::AnalyticsSortDirection]);
        shell.set_screen(shortcuts::SCREENS[0].id);
        let (step, _) = press(
            &mut shell,
            shortcuts::qt::key_ascii(b'S'),
            shortcuts::qt::MOD_ALT,
            "",
        );
        assert_eq!(
            step,
            Step::Pass,
            "sort keys are unbound off the analytics screen"
        );
    }

    #[test]
    fn quit_matches_and_reports_without_tearing_down() {
        let mut shell = shell_open(); // palette open: quit is Always-scoped
        let (step, effects) = press(
            &mut shell,
            shortcuts::qt::key_ascii(b'Q'),
            shortcuts::qt::MOD_CTRL,
            "q",
        );
        assert_eq!(step, Step::Do(ActionId::Quit));
        assert_eq!(effects, vec![Effect::Quit]);
        assert_eq!(
            shell.debug_match(shortcuts::qt::key_ascii(b'Q'), shortcuts::qt::MOD_CTRL, "q"),
            "app.quit"
        );
        assert_eq!(shell.debug_match(shortcuts::qt::KEY_F5, 0, ""), "");
    }

    #[test]
    fn nav_to_runs_the_same_registry_action() {
        let mut shell = ShellRust::default();
        let (moved, effects) = shell.nav_to(1);
        assert!(moved);
        assert!(effects.is_empty());
        assert_eq!(shell.current_screen.to_string(), "sessions");
        let (moved, _) = shell.nav_to(2);
        assert!(moved);
        assert_eq!(shell.current_screen.to_string(), "connect");
        // E1.4: the appended 4th rail seat is the logs screen; E2.2: the
        // 5th is cron; E2.4: the 6th is kanban.
        let (moved, _) = shell.nav_to(3);
        assert!(moved);
        assert_eq!(shell.current_screen.to_string(), "logs");
        let (moved, _) = shell.nav_to(4);
        assert!(moved);
        assert_eq!(shell.current_screen.to_string(), "cron");
        let (moved, _) = shell.nav_to(5);
        assert!(moved);
        assert_eq!(shell.current_screen.to_string(), "kanban");
        let (moved, _) = shell.nav_to(6);
        assert!(moved);
        assert_eq!(shell.current_screen.to_string(), "settings");
        let (moved, _) = shell.nav_to(9);
        assert!(!moved, "out-of-range rail index is rejected");
        assert_eq!(shell.current_screen.to_string(), "settings");
    }

    #[test]
    fn set_screen_is_a_noop_on_reselection() {
        let mut shell = ShellRust::default();
        shell.set_screen(shortcuts::SCREENS[0].id);
        assert_eq!(shell.current_screen.to_string(), "chat");
    }

    fn shell_open() -> ShellRust {
        let mut shell = ShellRust::default();
        shell.open_palette();
        shell
    }
}
