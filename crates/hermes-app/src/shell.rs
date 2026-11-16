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

use crate::chrome;
use crate::kanban_prefs;
use crate::notify;
use crate::shortcuts::{self, ActionId, KeyEvent, SCREENS};
use crate::switcher::{self, SessionItem};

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
    /// Q6: `app.new_chat` ran — the chat bridge starts a fresh session.
    NewChat,
    /// Q6: the switcher (or Alt+Up/Down) picked a stored session id.
    OpenSession(String),
    /// Quit / selftest verdict.
    Quit,
    /// Q7: `app.refresh` ran — QML reloads the current screen.
    Refresh,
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
        // ── session switcher (Q6): modal popup over the chat, own query ──
        #[qproperty(bool, switcher_open, cxx_name = "switcherOpen", READ, NOTIFY = state_changed)]
        #[qproperty(QString, switcher_query, cxx_name = "switcherQuery", READ, NOTIFY = state_changed)]
        #[qproperty(i32, switcher_index, cxx_name = "switcherIndex", READ, NOTIFY = state_changed)]
        #[qproperty(QStringList, switcher_labels, cxx_name = "switcherLabels", READ, NOTIFY = state_changed)]
        #[qproperty(QStringList, switcher_meta, cxx_name = "switcherMeta", READ, NOTIFY = state_changed)]
        // ── composer focus (T8 observes the signal / counts the bumps) ──
        #[qproperty(i32, composer_focus_seq, cxx_name = "composerFocusSeq", READ, NOTIFY = state_changed)]
        // ── sessions search focus (E1.2 mirror of the composer counter) ──
        #[qproperty(i32, search_focus_seq, cxx_name = "searchFocusSeq", READ, NOTIFY = state_changed)]
        // ── offscreen selftest mode (the QML replay driver attaches on it) ──
        #[qproperty(bool, selftest, READ, NOTIFY = state_changed)]
        // ── Q7 shell chrome: zoom, rail, window title, nav hints ──
        #[qproperty(i32, zoom_percent, cxx_name = "zoomPercent", READ, NOTIFY = state_changed)]
        #[qproperty(bool, rail_collapsed, cxx_name = "railCollapsed", READ, NOTIFY = state_changed)]
        #[qproperty(bool, desktop_notifications, cxx_name = "desktopNotifications", READ, NOTIFY = state_changed)]
        #[qproperty(bool, kanban_alerts, cxx_name = "kanbanAlerts", READ, NOTIFY = state_changed)]
        #[qproperty(QStringList, screen_hints, cxx_name = "screenHints", READ, NOTIFY = state_changed)]
        #[qproperty(QStringList, screen_short_labels, cxx_name = "screenShortLabels", READ, NOTIFY = state_changed)]
        #[qproperty(QString, current_label, cxx_name = "currentLabel", READ, NOTIFY = state_changed)]
        type Shell = super::ShellRust;

        /// Q7: a screen refresh was requested (F5 / Ctrl+R). QML runs the
        /// current page's reload through its bridge (the page is in QML).
        #[qsignal]
        #[cxx_name = "refreshRequested"]
        fn refresh_requested(self: Pin<&mut Self>);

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

        /// Q6: `app.new_chat` executed (Ctrl+N, from any screen). QML tells
        /// the chat bridge to start a fresh session.
        #[qsignal]
        #[cxx_name = "newChatRequested"]
        fn new_chat_requested(self: Pin<&mut Self>);

        /// Q6: the switcher or Alt+Up/Down picked a stored session id. QML
        /// resumes it on the chat bridge.
        #[qsignal]
        #[cxx_name = "openSessionRequested"]
        fn open_session_requested(self: Pin<&mut Self>, session_id: &QString);

        /// Card Q8c: a notification's click picked a kanban task. The shell has
        /// already switched to the kanban screen; QML selects the board and
        /// opens the task's detail.
        #[qsignal]
        #[cxx_name = "kanbanTaskRequested"]
        fn kanban_task_requested(self: Pin<&mut Self>, board: &QString, task_id: &QString);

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

        /// Q6: QML pushes the chat registry as a JSON array
        /// `[{"id","title","updated"}]` (most recent first) plus the bound
        /// session id. Unchanged input is a no-op.
        #[qinvokable]
        #[cxx_name = "setSwitcherSessions"]
        fn set_switcher_sessions(self: Pin<&mut Self>, json: &QString, current: &QString);

        /// Q7: the rail's collapse button runs the SAME registry action as
        /// Ctrl+B (`app.toggle_rail`).
        #[qinvokable]
        #[cxx_name = "toggleRail"]
        fn toggle_rail(self: Pin<&mut Self>);

        /// Q7: the saved window geometry as JSON
        /// (`{"x","y","width","height","maximized"}`, x/y omitted when
        /// unknown), or "" when no state was saved. Read once at startup.
        #[qinvokable]
        #[cxx_name = "savedGeometryJson"]
        fn saved_geometry_json(&self) -> QString;

        /// Q7: persist the window geometry (JSON as above) together with the
        /// current zoom, rail state and screen. A no-op in selftest mode.
        #[qinvokable]
        #[cxx_name = "persistWindowGeometry"]
        fn persist_window_geometry(self: Pin<&mut Self>, json: &QString);

        /// Q7: the rail's status word for the chat gateway label
        /// (connected / reconnecting / offline).
        #[qinvokable]
        #[cxx_name = "connectionState"]
        fn connection_state(&self, gateway_label: &QString) -> QString;

        /// Q8: QML reports whether the window is active (focused and not
        /// minimized). Background events notify only while this is false.
        #[qinvokable]
        #[cxx_name = "setWindowActive"]
        fn set_window_active(self: Pin<&mut Self>, active: bool);

        /// Q8b/Q8c: the pump Timer drains the notification clicks and raises
        /// the window for them (GUI thread only).
        #[qinvokable]
        #[cxx_name = "pumpAlerts"]
        fn pump_alerts(self: Pin<&mut Self>);

        /// Q8: the app-local "Desktop notifications" switch. Persists to
        /// window.json at once (selftest never writes).
        #[qinvokable]
        #[cxx_name = "setDesktopNotifications"]
        fn set_desktop_notifications(self: Pin<&mut Self>, enabled: bool);

        /// Card #1657: the app-local "Kanban alerts" switch. Persists to
        /// window.json at once (selftest never writes).
        #[qinvokable]
        #[cxx_name = "setKanbanAlerts"]
        fn set_kanban_alerts(self: Pin<&mut Self>, enabled: bool);

        /// Q10: the chat page reports whether an inline prompt waits, so the
        /// prompt keys (Alt+Y, Alt+1..9, Tab) are live only then.
        #[qinvokable]
        #[cxx_name = "setPromptPending"]
        fn set_prompt_pending(self: Pin<&mut Self>, pending: bool);

        /// Q11: the chat page reports whether the slash-command popup is open,
        /// so its keys (Up/Down/Tab/Enter/Esc) are live only then.
        #[qinvokable]
        #[cxx_name = "setSlashOpen"]
        fn set_slash_open(self: Pin<&mut Self>, open: bool);

        /// Q23: the chat page reports whether a model or reasoning picker is
        /// open, so its keys (Up/Down/Enter/Esc) are live only then.
        #[qinvokable]
        #[cxx_name = "setPickerOpen"]
        fn set_picker_open(self: Pin<&mut Self>, open: bool);

        /// The kanban task detail reports whether its confirm prompt is open,
        /// so Enter / Esc / Backspace are live only then (ConfirmDialog scope).
        #[qinvokable]
        #[cxx_name = "setConfirmOpen"]
        fn set_confirm_open(self: Pin<&mut Self>, open: bool);

        /// t_83fc458a: the kanban page reports whether its board filter is
        /// open, so Enter / Esc are live for the filter only then.
        #[qinvokable]
        #[cxx_name = "setBoardFilterOpen"]
        fn set_board_filter_open(self: Pin<&mut Self>, open: bool);

        /// t_4379e8a5: the kanban page reports whether the maximized live log
        /// is open, so its Esc (KanbanLog scope) is live only then.
        #[qinvokable]
        #[cxx_name = "setLogOpen"]
        fn set_log_open(self: Pin<&mut Self>, open: bool);

        /// t_01bee4c7: the chat page reports whether the transcript holds
        /// keyboard focus, so the transcript keys (ChatTranscript scope) are
        /// live only then. The composer never reports it.
        #[qinvokable]
        #[cxx_name = "setTranscriptFocus"]
        fn set_transcript_focus(self: Pin<&mut Self>, focused: bool);

        /// Card t_517f88be: the QML page calls this while a chat command is
        /// being routed (synchronously, inside the `chatCommandRequested`
        /// emit) when nothing took it. `handleKey` then reports the key as
        /// not handled, so it is not swallowed. Ignored outside a key event.
        #[qinvokable]
        #[cxx_name = "declineKey"]
        fn decline_key(self: Pin<&mut Self>);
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
    switcher_open: bool,
    /// Q10: an inline approval or clarify prompt waits (reported by the chat page).
    prompt_pending: bool,
    /// Q11: the slash-command popup is open (reported by the chat page).
    slash_open: bool,
    picker_open: bool,
    /// The kanban detail's confirm prompt is open (reported by the page).
    confirm_open: bool,
    /// t_4379e8a5: the kanban maximized live log is open (KanbanLog scope).
    log_open: bool,
    /// t_83fc458a: the kanban board filter is open (KanbanBoardFilter scope).
    board_filter_open: bool,
    /// t_01bee4c7: the chat transcript holds keyboard focus (reported by the page).
    transcript_focus: bool,
    /// Card t_517f88be: the page declined the chat command being routed.
    key_declined: bool,
    switcher_query: QString,
    switcher_index: i32,
    switcher_labels: QStringList,
    switcher_meta: QStringList,
    composer_focus_seq: i32,
    search_focus_seq: i32,
    selftest: bool,
    /// Filtered action ids behind `palette_ids` (registry order or fuzzy
    /// ranked); index arithmetic and commits resolve through these.
    filtered: Vec<&'static str>,
    /// Q6 switcher data: the pushed registry, its raw JSON (change check),
    /// the bound session id and the filtered row indexes behind the labels.
    switcher_items: Vec<SessionItem>,
    switcher_raw: String,
    switcher_current: String,
    switcher_filtered: Vec<usize>,
    /// Q7 chrome: the saved geometry (None until a state file was read or a
    /// geometry was persisted) and the rail's static hint/short-label rows.
    geometry: Option<chrome::SavedWindow>,
    zoom_percent: i32,
    rail_collapsed: bool,
    desktop_notifications: bool,
    kanban_alerts: bool,
    screen_hints: QStringList,
    screen_short_labels: QStringList,
    current_label: QString,
}

impl Default for ShellRust {
    fn default() -> Self {
        // Selftest and unit tests never read the user's file, so the replay
        // and the test fixtures stay deterministic.
        let selftest = std::env::args().any(|arg| arg == "--selftest");
        let saved = if selftest || cfg!(test) {
            None
        } else {
            chrome::default_window_path().and_then(|path| chrome::load_from(&path))
        };
        let landing = saved
            .as_ref()
            .and_then(|s| SCREENS.iter().find(|screen| screen.id == s.screen))
            .unwrap_or(&SCREENS[0]);
        // Q8: the saved switch seeds the notification gate before any engine runs.
        let desktop_notifications = saved.as_ref().is_none_or(|s| s.desktop_notifications);
        notify::gate().set_enabled(desktop_notifications);
        // Card #1657: the saved Kanban alerts switch seeds the gate the same way.
        let kanban_alerts = saved.as_ref().is_none_or(|s| s.kanban_alerts);
        notify::gate().set_kanban_enabled(kanban_alerts);
        Self {
            // First registry screen is the landing screen (unless restored).
            current_screen: QString::from(landing.id),
            screen_ids: qsl(SCREENS.iter().map(|s| s.id)),
            screen_labels: qsl(SCREENS.iter().map(|s| s.label)),
            palette_open: false,
            palette_query: QString::default(),
            palette_index: 0,
            palette_ids: QStringList::default(),
            palette_labels: QStringList::default(),
            palette_sequences: QStringList::default(),
            switcher_open: false,
            prompt_pending: false,
            slash_open: false,
            picker_open: false,
            confirm_open: false,
            log_open: false,
            board_filter_open: false,
            transcript_focus: false,
            key_declined: false,
            switcher_query: QString::default(),
            switcher_index: 0,
            switcher_labels: QStringList::default(),
            switcher_meta: QStringList::default(),
            composer_focus_seq: 0,
            search_focus_seq: 0,
            selftest,
            filtered: Vec::new(),
            switcher_items: Vec::new(),
            switcher_raw: String::new(),
            switcher_current: String::new(),
            switcher_filtered: Vec::new(),
            geometry: saved.as_ref().map(|s| chrome::SavedWindow {
                screen: String::new(),
                ..s.clone()
            }),
            zoom_percent: saved
                .as_ref()
                .map_or(chrome::ZOOM_DEFAULT, |s| s.zoom_percent),
            rail_collapsed: saved.as_ref().is_some_and(|s| s.rail_collapsed),
            desktop_notifications,
            kanban_alerts,
            screen_hints: qsl_owned(SCREENS.iter().map(|s| chrome::rail_hint(s.id))),
            screen_short_labels: qsl(SCREENS.iter().map(|s| chrome::screen_short_label(s.id))),
            current_label: QString::from(landing.label),
        }
    }
}

impl ShellRust {
    /// Recompute the palette rows for the current screen + query and clamp
    /// the selection into range (0 when the list is empty).
    fn refresh_palette(&mut self) {
        let screen = self.current_screen.to_string();
        let query = self.palette_query.to_string();
        let actions = shortcuts::fuzzy_filter(&screen, self.confirm_open, &query);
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
            let label = SCREENS
                .iter()
                .find(|s| s.id == screen)
                .map_or(screen, |s| s.label);
            self.current_label = QString::from(label);
        }
    }

    /// The persisted view of the shell: geometry (when known) plus the zoom,
    /// rail state and the current screen.
    fn snapshot(&self) -> chrome::SavedWindow {
        let geometry = self.geometry.clone().unwrap_or_default();
        chrome::SavedWindow {
            zoom_percent: self.zoom_percent,
            rail_collapsed: self.rail_collapsed,
            screen: self.current_screen.to_string(),
            desktop_notifications: self.desktop_notifications,
            kanban_alerts: self.kanban_alerts,
            ..geometry
        }
    }

    /// Q8: write the current view to window.json unless this is selftest.
    fn save_state(&self) {
        if self.selftest {
            return;
        }
        let Some(path) = chrome::default_window_path() else {
            return;
        };
        // t_beb2a1fe: the Kanban prefs live in the same file but belong to the
        // Kanban bridge, which writes them as the owner changes them. Keep
        // what is on disk so the shell's startup copy never clobbers them.
        let on_disk = chrome::load_from(&path).unwrap_or_default();
        let snapshot = kanban_prefs::carry_over(self.snapshot(), &on_disk);
        if let Err(err) = chrome::save_to(&path, &snapshot) {
            eprintln!("window state not saved to {}: {err}", path.display());
        }
    }

    /// Pure registry dispatch of one raw key event against the runtime
    /// state: modal palette edits first, then scoped action matching.
    fn key_step(&mut self, event: &KeyEvent) -> Step {
        if self.palette_open || self.switcher_open {
            // Modal popups (palette, Q6 switcher): printable characters and
            // Backspace edit the open popup's Rust-owned query BEFORE action
            // matching (protocol-notes, card T6) — so printing `?` never
            // re-opens the palette.
            if shortcuts::is_edit_char(event) || shortcuts::is_edit_backspace(event) {
                let edit_char = shortcuts::is_edit_char(event);
                if self.palette_open {
                    let mut query = self.palette_query.to_string();
                    if edit_char {
                        query.push(event.text.chars().next().expect("single-char edit"));
                    } else {
                        query.pop();
                    }
                    self.palette_query = QString::from(query.as_str());
                    self.refresh_palette();
                } else {
                    let mut query = self.switcher_query.to_string();
                    if edit_char {
                        query.push(event.text.chars().next().expect("single-char edit"));
                    } else {
                        query.pop();
                    }
                    self.switcher_query = QString::from(query.as_str());
                    self.refresh_switcher();
                }
                return Step::Consumed;
            }
            return self.match_step(event);
        }
        self.match_step(event)
    }

    /// Scoped action match (no edits), used by both dispatch paths above.
    fn match_step(&mut self, event: &KeyEvent) -> Step {
        let screen = self.current_screen.to_string();
        let ctx = shortcuts::MatchCtx {
            palette_open: self.palette_open,
            switcher_open: self.switcher_open,
            prompt_pending: self.prompt_pending,
            slash_open: self.slash_open,
            picker_open: self.picker_open,
            confirm_open: self.confirm_open,
            log_open: self.log_open,
            board_filter_open: self.board_filter_open,
            transcript_focus: self.transcript_focus,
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
            // t_83fc458a: Alt+F opens the filter; Esc closes it. Enter (commit)
            // leaves the flag to the page, which reports it once it closes.
            ActionId::KanbanBoardFilter | ActionId::KanbanBoardFilterCancel => {
                self.board_filter_open = id == ActionId::KanbanBoardFilter;
                shortcuts::kanban_command_name(id)
                    .map(Effect::Kanban)
                    .into_iter()
                    .collect()
            }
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
            | ActionId::KanbanArchive
            | ActionId::KanbanWorkerOpen
            | ActionId::KanbanLogOpen
            | ActionId::KanbanLogClose
            | ActionId::KanbanConfirm
            | ActionId::KanbanConfirmCancel
            | ActionId::KanbanBoardTab1
            | ActionId::KanbanBoardTab2
            | ActionId::KanbanBoardTab3
            | ActionId::KanbanBoardTab4
            | ActionId::KanbanBoardFilterCommit => {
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
            | ActionId::ChatCopyLastAgent
            | ActionId::ChatSend
            | ActionId::ChatRecallPrev
            | ActionId::ChatRecallNext
            | ActionId::ChatEscape
            | ActionId::ChatInterrupt
            | ActionId::ChatQueue
            | ActionId::ChatToggleProcesses
            | ActionId::PromptChoice1
            | ActionId::PromptChoice2
            | ActionId::PromptChoice3
            | ActionId::PromptChoice4
            | ActionId::PromptAllowOnce
            | ActionId::PromptDeny
            | ActionId::PromptFocus
            | ActionId::PromptChoice5
            | ActionId::PromptChoice6
            | ActionId::PromptChoice7
            | ActionId::PromptChoice8
            | ActionId::PromptChoice9
            | ActionId::PromptFocusPrev
            | ActionId::PromptSubmit
            | ActionId::PromptEscape
            | ActionId::PromptToggle
            | ActionId::SlashNext
            | ActionId::SlashPrev
            | ActionId::SlashAccept
            | ActionId::SlashClose
            | ActionId::ChatTranscriptUp
            | ActionId::ChatTranscriptDown
            | ActionId::ChatTranscriptFirst
            | ActionId::ChatTranscriptLast
            | ActionId::ChatTranscriptToggle
            | ActionId::ChatTranscriptLeave
            | ActionId::ChatTranscriptCopy
            | ActionId::ChatToggleBlocks
            | ActionId::ChatModelPicker
            | ActionId::ChatReasoningPicker
            | ActionId::ChatPickerUp
            | ActionId::ChatPickerDown
            | ActionId::ChatPickerCommit
            | ActionId::ChatPickerCancel => {
                // Q5/Q6: the chat screen runs the named command (the
                // composer or the transcript, see ChatScreen.qml).
                shortcuts::chat_command_name(id)
                    .map(Effect::Chat)
                    .into_iter()
                    .collect()
            }
            ActionId::NewChat => {
                // Q6: global — close any popup, land on the chat screen and
                // let the chat bridge start a fresh session.
                self.close_palette();
                self.close_switcher();
                self.set_screen(shortcuts::SCREENS[0].id);
                vec![Effect::NewChat]
            }
            ActionId::ChatSessionPrev => self.step_session(-1),
            ActionId::ChatSessionNext => self.step_session(1),
            ActionId::OpenSwitcher => {
                self.open_switcher();
                Vec::new()
            }
            ActionId::SwitcherMoveUp => {
                self.switcher_index = (self.switcher_index - 1).max(0);
                Vec::new()
            }
            ActionId::SwitcherMoveDown => {
                let count = self.switcher_filtered.len() as i32;
                if count > 0 {
                    self.switcher_index = (self.switcher_index + 1).min(count - 1);
                }
                Vec::new()
            }
            ActionId::SwitcherCommit => {
                let Some(&item) = self.switcher_filtered.get(self.switcher_index as usize) else {
                    // Empty list: the key is consumed, nothing runs.
                    return Vec::new();
                };
                let id = self.switcher_items[item].id.clone();
                self.close_switcher();
                let mut effects = Vec::new();
                if id != self.switcher_current {
                    effects.push(Effect::OpenSession(id));
                }
                // Typing resumes in the composer after a pick.
                effects.push(Effect::ComposerFocus);
                effects
            }
            ActionId::SwitcherCancel => {
                self.close_switcher();
                vec![Effect::ComposerFocus]
            }
            ActionId::FocusComposer => {
                self.composer_focus_seq += 1;
                vec![Effect::ComposerFocus]
            }
            ActionId::FocusSearch => {
                self.search_focus_seq += 1;
                vec![Effect::SearchFocus]
            }
            ActionId::AppRefresh => vec![Effect::Refresh],
            ActionId::ShellNextScreen | ActionId::ShellPrevScreen => {
                let delta = if id == ActionId::ShellNextScreen {
                    1
                } else {
                    -1
                };
                let next = chrome::cycle_screen(&self.current_screen.to_string(), delta);
                self.set_screen(next);
                Vec::new()
            }
            ActionId::ZoomIn => {
                self.zoom_percent = chrome::zoom_step(self.zoom_percent, 1);
                Vec::new()
            }
            ActionId::ZoomOut => {
                self.zoom_percent = chrome::zoom_step(self.zoom_percent, -1);
                Vec::new()
            }
            ActionId::ZoomReset => {
                self.zoom_percent = chrome::zoom_step(self.zoom_percent, 0);
                Vec::new()
            }
            ActionId::ToggleRail => {
                self.rail_collapsed = !self.rail_collapsed;
                Vec::new()
            }
            ActionId::ToggleDesktopNotifications => {
                self.desktop_notifications = !self.desktop_notifications;
                notify::gate().set_enabled(self.desktop_notifications);
                self.save_state();
                Vec::new()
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
            switcher_open: self.switcher_open,
            prompt_pending: self.prompt_pending,
            slash_open: self.slash_open,
            picker_open: self.picker_open,
            confirm_open: self.confirm_open,
            log_open: self.log_open,
            board_filter_open: self.board_filter_open,
            transcript_focus: self.transcript_focus,
            current_screen: &screen,
        };
        let event = KeyEvent { key, mods, text };
        match shortcuts::dispatch(&ctx, &event) {
            Some(action) => action.id,
            None => "",
        }
    }

    /// Q6: open the switcher on a fresh query, first row selected.
    fn open_switcher(&mut self) {
        self.switcher_open = true;
        self.switcher_query = QString::default();
        self.switcher_index = 0;
        self.refresh_switcher();
    }

    /// Q6: close the switcher and reset its query buffer.
    fn close_switcher(&mut self) {
        self.switcher_open = false;
        self.switcher_query = QString::default();
        self.switcher_index = 0;
    }

    /// Q6: recompute the switcher rows for the query, clamp the selection.
    fn refresh_switcher(&mut self) {
        let query = self.switcher_query.to_string();
        self.switcher_filtered = switcher::filter(&self.switcher_items, &query);
        let now = crate::chat::now_ms();
        self.switcher_labels = qsl_owned(
            self.switcher_filtered
                .iter()
                .map(|&i| self.switcher_items[i].label().to_owned()),
        );
        self.switcher_meta = qsl_owned(
            self.switcher_filtered
                .iter()
                .map(|&i| switcher::relative_time(now, self.switcher_items[i].updated)),
        );
        let count = self.switcher_filtered.len() as i32;
        self.switcher_index = if count == 0 {
            0
        } else {
            self.switcher_index.clamp(0, count - 1)
        };
    }

    /// Q6: alt+up/down — the neighbouring session in the registry list
    /// (no wrap). With no bound session, down lands on the first row and up
    /// on the last.
    fn step_session(&self, delta: i64) -> Vec<Effect> {
        let items = &self.switcher_items;
        if items.is_empty() {
            return Vec::new();
        }
        let current = items
            .iter()
            .position(|item| item.id == self.switcher_current);
        let last = items.len() as i64 - 1;
        let next = match current {
            Some(i) => (i as i64 + delta).clamp(0, last),
            None if delta > 0 => 0,
            None => last,
        };
        if Some(next as usize) == current {
            return Vec::new();
        }
        vec![Effect::OpenSession(items[next as usize].id.clone())]
    }

    /// Q6: take a pushed registry. Returns true when the data changed.
    fn load_switcher(&mut self, raw: &str, current: &str) -> bool {
        if self.switcher_raw == raw && self.switcher_current == current {
            return false;
        }
        self.switcher_raw = raw.to_owned();
        self.switcher_items = switcher::parse_items(raw);
        self.switcher_current = current.to_owned();
        self.refresh_switcher();
        true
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

fn qsl_owned(items: impl IntoIterator<Item = String>) -> QStringList {
    items
        .into_iter()
        .map(|s| QString::from(s.as_str()))
        .collect()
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
                // Card t_517f88be: a page that declines the routed command
                // answers synchronously (declineKey inside the emit), so the
                // key is reported unhandled and reaches the focused item.
                self.as_mut().rust_mut().get_mut().key_declined = false;
                self.as_mut().emit_effects(effects);
                !std::mem::take(&mut self.as_mut().rust_mut().get_mut().key_declined)
            }
        }
    }

    pub fn set_switcher_sessions(mut self: Pin<&mut Self>, json: &QString, current: &QString) {
        let json = json.to_string();
        let current = current.to_string();
        let changed = self
            .as_mut()
            .rust_mut()
            .get_mut()
            .load_switcher(&json, &current);
        if changed {
            self.as_mut().state_changed();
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

    /// Q7: the rail's collapse button — the same registry action as Ctrl+B.
    pub fn toggle_rail(mut self: Pin<&mut Self>) {
        self.as_mut()
            .rust_mut()
            .get_mut()
            .execute_action(ActionId::ToggleRail);
        self.as_mut().state_changed();
    }

    pub fn saved_geometry_json(&self) -> QString {
        QString::from(
            self.rust()
                .geometry
                .as_ref()
                .map(chrome::geometry_json)
                .unwrap_or_default()
                .as_str(),
        )
    }

    pub fn connection_state(&self, gateway_label: &QString) -> QString {
        QString::from(chrome::connection_state(&gateway_label.to_string()))
    }

    /// Q8: QML reports focus. Minimized windows count as inactive (QML folds
    /// the visibility into the flag it sends).
    pub fn set_window_active(self: Pin<&mut Self>, active: bool) {
        notify::gate().set_window_active(active);
    }

    /// Q8c: GUI-thread pump for notification clicks (see notify::take_activations).
    /// A click raises the window and routes the notice. Notices never raise
    /// the window on their own (card t_199ca5b3).
    pub fn pump_alerts(mut self: Pin<&mut Self>) {
        let targets = crate::notify::take_activations();
        if targets.is_empty() {
            return;
        }
        crate::window_alert::raise();
        for target in &targets {
            self.as_mut().route_notice(target);
        }
    }

    /// Card Q8c: open what a notification's click points at. The window is
    /// raised by the caller; `Window` has nothing more to open.
    fn route_notice(mut self: Pin<&mut Self>, target: &notify::Target) {
        match target {
            notify::Target::Window => {}
            notify::Target::Chat { session_key } => {
                self.as_mut().nav_to(screen_index("chat"));
                self.as_mut()
                    .open_session_requested(&QString::from(session_key.as_str()));
            }
            notify::Target::Kanban { board, task_id } => {
                self.as_mut().nav_to(screen_index("kanban"));
                self.as_mut().kanban_task_requested(
                    &QString::from(board.as_str()),
                    &QString::from(task_id.as_str()),
                );
            }
        }
    }

    /// Q10: the chat page reports the pending-prompt flag (drives the scope).
    pub fn set_prompt_pending(mut self: Pin<&mut Self>, pending: bool) {
        self.as_mut().rust_mut().get_mut().prompt_pending = pending;
    }

    /// Q11: the chat page reports the slash popup state (drives its scope).
    pub fn set_slash_open(mut self: Pin<&mut Self>, open: bool) {
        self.as_mut().rust_mut().get_mut().slash_open = open;
    }

    /// Q23: the chat page reports the model/reasoning picker state.
    pub fn set_picker_open(mut self: Pin<&mut Self>, open: bool) {
        self.as_mut().rust_mut().get_mut().picker_open = open;
    }

    /// t_01bee4c7: the transcript reports its keyboard focus (drives the
    /// ChatTranscript scope).
    pub fn set_transcript_focus(mut self: Pin<&mut Self>, focused: bool) {
        self.as_mut().rust_mut().get_mut().transcript_focus = focused;
    }

    /// The kanban page reports its maximized live log (drives the KanbanLog
    /// scope); the palette rows are refreshed like the confirm flag's.
    pub fn set_log_open(mut self: Pin<&mut Self>, open: bool) {
        let state = self.as_mut().rust_mut().get_mut();
        state.log_open = open;
        if state.palette_open {
            state.refresh_palette();
        }
    }

    /// t_83fc458a: the kanban page reports its board filter (drives the
    /// KanbanBoardFilter scope).
    pub fn set_board_filter_open(mut self: Pin<&mut Self>, open: bool) {
        let state = self.as_mut().rust_mut().get_mut();
        state.board_filter_open = open;
    }

    /// The kanban detail reports its confirm prompt (drives the ConfirmDialog
    /// scope). The palette rows are refreshed so `?` lists the keys live.
    pub fn set_confirm_open(mut self: Pin<&mut Self>, open: bool) {
        let state = self.as_mut().rust_mut().get_mut();
        state.confirm_open = open;
        if state.palette_open {
            state.refresh_palette();
        }
    }

    /// Card t_517f88be: the page declined the chat command being routed
    /// (only meaningful during the emit inside `handleKey`).
    pub fn decline_key(mut self: Pin<&mut Self>) {
        self.as_mut().rust_mut().get_mut().key_declined = true;
    }

    /// Q8: the app-local "Desktop notifications" switch (Settings → Desktop
    /// and the palette action share this path).
    pub fn set_desktop_notifications(mut self: Pin<&mut Self>, enabled: bool) {
        let shell = self.as_mut().rust_mut().get_mut();
        if shell.desktop_notifications == enabled {
            return;
        }
        shell.desktop_notifications = enabled;
        notify::gate().set_enabled(enabled);
        shell.save_state();
        self.as_mut().state_changed();
    }

    /// Card #1657: the app-local "Kanban alerts" switch (Settings → Desktop).
    pub fn set_kanban_alerts(mut self: Pin<&mut Self>, enabled: bool) {
        let shell = self.as_mut().rust_mut().get_mut();
        if shell.kanban_alerts == enabled {
            return;
        }
        shell.kanban_alerts = enabled;
        notify::gate().set_kanban_enabled(enabled);
        shell.save_state();
        self.as_mut().state_changed();
    }

    /// Q7: QML reports the window geometry; Rust merges it with the zoom, rail
    /// state and screen and writes the state file. Selftest never writes.
    pub fn persist_window_geometry(mut self: Pin<&mut Self>, json: &QString) {
        let reported = chrome::parse(&json.to_string());
        let shell = self.as_mut().rust_mut().get_mut();
        shell.geometry = Some(reported);
        if shell.selftest {
            return;
        }
        let Some(path) = chrome::default_window_path() else {
            return;
        };
        if let Err(err) = chrome::save_to(&path, &shell.snapshot()) {
            // The failure carries the path only, never any state content.
            eprintln!("window state not saved to {}: {err}", path.display());
        }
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
                Effect::Refresh => self.as_mut().refresh_requested(),
                Effect::Kanban(command) => self
                    .as_mut()
                    .kanban_command_requested(&QString::from(command)),
                Effect::Chat(command) => self
                    .as_mut()
                    .chat_command_requested(&QString::from(command)),
                Effect::NewChat => self.as_mut().new_chat_requested(),
                Effect::OpenSession(id) => self
                    .as_mut()
                    .open_session_requested(&QString::from(id.as_str())),
            }
        }
    }
}

/// Index of a screen on the nav rail (`nav_to` takes it); 0 when unknown.
fn screen_index(id: &str) -> i32 {
    shortcuts::SCREENS
        .iter()
        .position(|screen| screen.id == id)
        .map_or(0, |index| index as i32)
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
                "shell.screen_next",
                "shell.screen_prev",
                "app.zoom_in",
                "app.zoom_out",
                "app.zoom_reset",
                "app.toggle_rail",
                "app.toggle_desktop_notifications",
                "app.settings",
                "chat.focus_composer",
                "app.open_palette",
                "app.quit",
                "chat.page_up",
                "chat.page_down",
                "chat.scroll_top",
                "chat.scroll_bottom",
                "chat.copy_last_agent",
                "chat.toggle_blocks",
                "app.new_chat",
                "chat.open_switcher",
                "chat.model_picker",
                "chat.reasoning_picker",
                "chat.slash_next",
                "chat.slash_prev",
                "chat.slash_accept",
                "chat.slash_close",
                "chat.transcript_up",
                "chat.transcript_down",
                "chat.transcript_first",
                "chat.transcript_last",
                "chat.transcript_toggle",
                "chat.transcript_leave",
                "chat.transcript_copy",
                "chat.send",
                "chat.recall_prev",
                "chat.recall_next",
                "chat.escape",
                "chat.interrupt",
                "chat.queue",
                "chat.toggle_processes",
                "chat.switch_prev",
                "chat.switch_next",
                "app.refresh",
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
                "app.toggle_rail",
                "shell.screen_next",
                "app.new_chat",
                "app.toggle_desktop_notifications",
                "chat.slash_next",
                "shell.screen_prev",
                "chat.recall_next",
                "app.open_palette",
                "chat.reasoning_picker",
                "chat.copy_last_agent",
                "chat.send",
                "chat.page_up",
                "chat.page_down",
                "chat.scroll_top",
                "chat.scroll_bottom",
                "chat.toggle_blocks",
                "chat.transcript_up",
                "chat.transcript_down",
                "chat.transcript_first",
                "chat.transcript_last",
                "chat.transcript_toggle",
                "chat.transcript_leave",
                "chat.transcript_copy",
                "chat.escape",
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
                "shell.screen_next",
                "app.toggle_rail",
                "app.toggle_desktop_notifications",
                "app.new_chat",
                "chat.slash_next",
                "chat.recall_next",
                "chat.switch_next",
                "shell.screen_prev",
                "app.zoom_in",
                "app.settings",
                "app.open_palette",
                "chat.page_up",
                "chat.page_down",
                "chat.scroll_top",
                "chat.scroll_bottom",
                "chat.copy_last_agent",
                "chat.toggle_blocks",
                "chat.open_switcher",
                "chat.model_picker",
                "chat.reasoning_picker",
                "chat.slash_prev",
                "chat.slash_accept",
                "chat.slash_close",
                "chat.transcript_up",
                "chat.transcript_down",
                "chat.transcript_first",
                "chat.transcript_last",
                "chat.transcript_toggle",
                "chat.transcript_leave",
                "chat.transcript_copy",
                "chat.send",
                "chat.escape",
                "chat.interrupt",
                "chat.queue",
                "chat.switch_prev",
                "app.refresh",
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
        assert_eq!(shell.filtered, vec!["nav.connect", "chat.reasoning_picker"]);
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
        let mut shell = shell_open(); // 50 rows on the chat screen (Q7 added 8, Q8 one, Q11 four, queue one, t_01bee4c7 seven, Q22 copy one, Q23 two)
        for _ in 0..50 {
            press(&mut shell, shortcuts::qt::KEY_DOWN, 0, "");
        }
        assert_eq!(shell.palette_index, 49);
        for _ in 0..50 {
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

    use crate::shortcuts::qt;

    fn sessions_json() -> &'static str {
        r#"[{"id":"s-a","title":"Alpha chat","updated":1000},{"id":"s-b","title":"Deploy notes","updated":900},{"id":"s-c","title":"","updated":800}]"#
    }

    /// The chat screen with three stored sessions; `s-b` is bound.
    fn chat_shell() -> ShellRust {
        let mut shell = ShellRust::default();
        shell.set_screen("chat");
        assert!(shell.load_switcher(sessions_json(), "s-b"));
        shell
    }

    const CTRL: i32 = qt::MOD_CTRL;
    const ALT: i32 = qt::MOD_ALT;
    const SHIFT: i32 = qt::MOD_SHIFT;

    #[test]
    fn ctrl_k_opens_the_switcher_filters_and_commits_a_pick() {
        let mut shell = chat_shell();
        let (step, effects) = press(&mut shell, qt::key_ascii(b'K'), CTRL, "k");
        assert_eq!(step, Step::Do(ActionId::OpenSwitcher));
        assert!(effects.is_empty());
        assert!(shell.switcher_open);
        assert_eq!(
            shell.switcher_filtered.len(),
            3,
            "all three sessions listed on open"
        );
        // typing filters the switcher (not the composer, not the palette)
        type_into_switcher(&mut shell, "alp");
        assert!(shell.switcher_open);
        assert_eq!(shell.switcher_query.to_string(), "alp");
        assert_eq!(shell.switcher_filtered, vec![0]);
        // Enter opens the selected session and returns focus to the composer
        let (step, effects) = press(&mut shell, qt::KEY_RETURN, 0, "\r");
        assert_eq!(step, Step::Do(ActionId::SwitcherCommit));
        assert_eq!(
            effects,
            vec![Effect::OpenSession("s-a".to_owned()), Effect::ComposerFocus]
        );
        assert!(!shell.switcher_open);
    }

    /// Type lowercase letters a/l/p into the open switcher (test helper).
    fn type_into_switcher(shell: &mut ShellRust, text: &str) {
        for ch in text.chars() {
            let code = qt::key_ascii(ch.to_ascii_uppercase() as u8);
            let text: &'static str = match ch {
                'a' => "a",
                'l' => "l",
                'p' => "p",
                other => unreachable!("test types only a/l/p, got {other}"),
            };
            let (step, _) = press(shell, code, 0, text);
            assert_eq!(step, Step::Consumed, "typing into the switcher is consumed");
        }
    }

    #[test]
    fn switcher_arrows_move_and_escape_closes_back_to_the_composer() {
        let mut shell = chat_shell();
        press(&mut shell, qt::key_ascii(b'K'), CTRL, "k");
        let (_, _) = press(&mut shell, qt::KEY_DOWN, 0, "");
        assert_eq!(shell.switcher_index, 1);
        let (_, _) = press(&mut shell, qt::KEY_DOWN, 0, "");
        let (_, _) = press(&mut shell, qt::KEY_DOWN, 0, "");
        assert_eq!(shell.switcher_index, 2, "down clamps at the last row");
        let (step, effects) = press(&mut shell, qt::KEY_ESCAPE, 0, "");
        assert_eq!(step, Step::Do(ActionId::SwitcherCancel));
        assert_eq!(effects, vec![Effect::ComposerFocus]);
        assert!(!shell.switcher_open);
    }

    #[test]
    fn switcher_is_chat_scoped_and_modal() {
        let mut shell = chat_shell();
        // Ctrl+K does nothing on another screen
        shell.set_screen("sessions");
        let (step, _) = press(&mut shell, qt::key_ascii(b'K'), CTRL, "k");
        assert_eq!(step, Step::Pass);
        shell.set_screen("chat");
        press(&mut shell, qt::key_ascii(b'K'), CTRL, "k");
        // navigation is blocked while the switcher is open
        let (step, _) = press(&mut shell, qt::key_ascii(b'1'), CTRL, "");
        assert_eq!(step, Step::Pass, "Ctrl+1 must not fire over the switcher");
        assert_eq!(shell.current_screen.to_string(), "chat");
    }

    #[test]
    fn switcher_on_an_empty_list_commit_consumes_and_stays_open() {
        let mut shell = ShellRust::default();
        shell.set_screen("chat");
        shell.load_switcher("[]", "");
        press(&mut shell, qt::key_ascii(b'K'), CTRL, "k");
        let (step, effects) = press(&mut shell, qt::KEY_RETURN, 0, "\r");
        assert_eq!(step, Step::Do(ActionId::SwitcherCommit));
        assert!(effects.is_empty());
        assert!(!shell.switcher_open || shell.switcher_filtered.is_empty());
    }

    #[test]
    fn alt_up_and_down_step_through_the_session_list() {
        let mut shell = chat_shell(); // bound: s-b (middle)
        let (step, effects) = press(&mut shell, qt::KEY_DOWN, ALT, "");
        assert_eq!(step, Step::Do(ActionId::ChatSessionNext));
        assert_eq!(effects, vec![Effect::OpenSession("s-c".to_owned())]);
        let (_, effects) = press(&mut shell, qt::KEY_UP, ALT, "");
        assert_eq!(effects, vec![Effect::OpenSession("s-a".to_owned())]);
        // no wrap past the ends: the first session has no previous
        shell.load_switcher(sessions_json(), "s-a");
        let (_, effects) = press(&mut shell, qt::KEY_UP, ALT, "");
        assert!(effects.is_empty());
    }

    #[test]
    fn ctrl_n_starts_a_new_chat_from_any_screen_and_closes_popups() {
        let mut shell = ShellRust::default();
        shell.set_screen("kanban");
        shell.open_palette();
        let (step, effects) = press(&mut shell, qt::key_ascii(b'N'), CTRL, "n");
        assert_eq!(step, Step::Do(ActionId::NewChat));
        assert_eq!(effects, vec![Effect::NewChat]);
        assert_eq!(shell.current_screen.to_string(), "chat");
        assert!(!shell.palette_open);
    }

    #[test]
    fn composer_keys_are_registry_commands_on_the_chat_screen() {
        let mut shell = chat_shell();
        let chat = |name: &'static str| vec![Effect::Chat(name)];
        assert_eq!(
            press(&mut shell, qt::KEY_ESCAPE, 0, "").1,
            chat("chat.escape"),
            "Esc is interrupt-or-leave-composer, decided by the screen"
        );
        assert_eq!(
            press(&mut shell, qt::KEY_UP, 0, "").1,
            chat("chat.recall_prev")
        );
        assert_eq!(
            press(&mut shell, qt::KEY_DOWN, 0, "").1,
            chat("chat.recall_next")
        );
        // Owner rule: Shift+Enter sends (keypad Enter too); plain Enter is a
        // newline, so the registry passes it to the composer's TextArea.
        assert_eq!(
            press(&mut shell, qt::KEY_RETURN, SHIFT, "\r").1,
            chat("chat.send")
        );
        assert_eq!(
            press(&mut shell, qt::KEY_ENTER, qt::MOD_KEYPAD | SHIFT, "\r").1,
            chat("chat.send"),
            "Shift+keypad Enter sends too"
        );
        assert_eq!(
            press(&mut shell, qt::KEY_RETURN, 0, "\r").0,
            Step::Pass,
            "plain Enter is a newline: the registry does not claim it"
        );
        assert_eq!(
            press(&mut shell, qt::KEY_ENTER, qt::MOD_KEYPAD, "\r").0,
            Step::Pass,
            "plain keypad Enter is a newline too"
        );
        assert_eq!(
            press(&mut shell, qt::key_ascii(b'.'), CTRL, ".").1,
            chat("chat.interrupt")
        );
        assert_eq!(
            press(&mut shell, qt::key_ascii(b'P'), CTRL | SHIFT, "P").1,
            chat("chat.toggle_processes")
        );
        assert_eq!(
            press(&mut shell, qt::KEY_RETURN, ALT, "\r").1,
            chat("chat.queue"),
            "Alt+Enter queues behind a running turn"
        );
    }

    #[test]
    fn q6_chat_keys_are_listed_for_the_palette_on_chat_only() {
        let chat_ids: Vec<&str> = shortcuts::listed_actions("chat", false)
            .iter()
            .map(|a| a.id)
            .collect();
        for id in [
            "app.new_chat",
            "chat.open_switcher",
            "chat.model_picker",
            "chat.reasoning_picker",
            "chat.slash_next",
            "chat.slash_prev",
            "chat.slash_accept",
            "chat.slash_close",
            "chat.send",
            "chat.recall_prev",
            "chat.recall_next",
            "chat.escape",
            "chat.interrupt",
            "chat.queue",
            "chat.toggle_processes",
            "chat.switch_prev",
            "chat.switch_next",
        ] {
            assert!(chat_ids.contains(&id), "{id} must be listed on chat");
        }
        let kanban_ids: Vec<&str> = shortcuts::listed_actions("kanban", false)
            .iter()
            .map(|a| a.id)
            .collect();
        assert!(!kanban_ids.contains(&"chat.send"));
        assert!(kanban_ids.contains(&"app.new_chat"));
    }

    fn shell_open() -> ShellRust {
        let mut shell = ShellRust::default();
        shell.open_palette();
        shell
    }

    /// Q7 shell keys: screen cycling, zoom bounds, rail collapse, settings,
    /// refresh and the F1 palette alias all go through the registry.
    #[test]
    fn q7_shell_keys_route_through_the_registry() {
        let mut shell = ShellRust::default();
        shell.set_screen("chat");
        // Ctrl+Tab / Ctrl+PgDn walk forward; Ctrl+Shift+Tab walks back.
        let (step, _) = press(&mut shell, qt::KEY_TAB, CTRL, "");
        assert_eq!(step, Step::Do(ActionId::ShellNextScreen));
        assert_eq!(shell.current_screen.to_string(), "sessions");
        assert_eq!(shell.current_label.to_string(), "Sessions");
        press(&mut shell, qt::KEY_PAGE_DOWN, CTRL, "");
        assert_eq!(shell.current_screen.to_string(), "connect");
        press(&mut shell, qt::KEY_BACKTAB, CTRL | SHIFT, "");
        assert_eq!(shell.current_screen.to_string(), "sessions");
        press(&mut shell, qt::KEY_TAB, CTRL | SHIFT, "");
        assert_eq!(shell.current_screen.to_string(), "chat");
        press(&mut shell, qt::KEY_PAGE_UP, CTRL, "");
        assert_eq!(
            shell.current_screen.to_string(),
            "analytics",
            "backward wraps"
        );

        // Ctrl+= / Ctrl+- step the zoom; Ctrl+0 resets; bounds hold at 70/200.
        assert_eq!(shell.zoom_percent, 100);
        press(&mut shell, qt::KEY_EQUAL, CTRL, "=");
        assert_eq!(shell.zoom_percent, 110);
        press(&mut shell, qt::KEY_PLUS, CTRL | SHIFT, "+");
        assert_eq!(shell.zoom_percent, 125);
        press(&mut shell, qt::KEY_MINUS, CTRL, "-");
        assert_eq!(shell.zoom_percent, 110);
        press(&mut shell, qt::key_ascii(b'0'), CTRL, "0");
        assert_eq!(shell.zoom_percent, 100, "Ctrl+0 resets");
        for _ in 0..20 {
            press(&mut shell, qt::KEY_EQUAL, CTRL, "=");
        }
        assert_eq!(shell.zoom_percent, chrome::ZOOM_MAX, "zoom stops at 200%");
        for _ in 0..20 {
            press(&mut shell, qt::KEY_MINUS, CTRL, "-");
        }
        assert_eq!(shell.zoom_percent, chrome::ZOOM_MIN, "zoom stops at 70%");

        // Ctrl+B collapses the rail; the state is what the snapshot persists.
        assert!(!shell.rail_collapsed);
        press(&mut shell, qt::key_ascii(b'B'), CTRL, "b");
        assert!(shell.rail_collapsed);

        // Ctrl+, opens settings; F5 refreshes the current screen (app.refresh).
        press(&mut shell, qt::key_ascii(b','), CTRL, ",");
        assert_eq!(shell.current_screen.to_string(), "settings");
        let (step, effects) = press(&mut shell, qt::KEY_F5, 0, "");
        assert_eq!(step, Step::Do(ActionId::AppRefresh));
        assert_eq!(effects, vec![Effect::Refresh]);

        // F1 is the palette alias of `?`.
        let (step, _) = press(&mut shell, qt::KEY_F1, 0, "");
        assert_eq!(step, Step::Do(ActionId::OpenPalette));
        assert!(shell.palette_open);
    }

    #[test]
    fn shell_chrome_is_main_scoped_and_stays_off_popups() {
        let mut shell = ShellRust::default();
        shell.open_palette();
        // Ctrl+B / zoom / cycling are Main-scoped: unbound over the palette.
        assert_eq!(
            shell.key_step(&ev(qt::key_ascii(b'B'), CTRL, "b")),
            Step::Pass,
            "rail toggle is unbound while the palette is open"
        );
        assert_eq!(
            shell.key_step(&ev(qt::key_ascii(b'='), CTRL, "=")),
            Step::Pass,
            "zoom is unbound while the palette is open"
        );
        assert_eq!(
            shell.key_step(&ev(qt::KEY_TAB, CTRL, "")),
            Step::Pass,
            "screen cycling is unbound while the palette is open"
        );
    }

    #[test]
    fn saved_chrome_restores_and_snapshots_roundtrip() {
        // A fresh shell (no file under the test) holds the defaults.
        let mut shell = ShellRust::default();
        assert_eq!(shell.zoom_percent, chrome::ZOOM_DEFAULT);
        assert!(!shell.rail_collapsed);
        // Geometry + zoom + rail + screen survive the persisted snapshot.
        shell.set_screen("logs");
        shell.zoom_percent = 150;
        shell.rail_collapsed = true;
        shell.geometry = Some(chrome::SavedWindow {
            x: Some(10),
            y: Some(20),
            width: 1200,
            height: 800,
            maximized: false,
            ..chrome::SavedWindow::default()
        });
        let saved = shell.snapshot();
        assert_eq!(chrome::parse(&chrome::to_json(&saved)), saved);
        assert_eq!(saved.screen, "logs");
        assert_eq!(saved.zoom_percent, 150);
        assert!(saved.rail_collapsed);
        assert_eq!((saved.width, saved.height), (1200, 800));
    }

    #[test]
    fn rail_hints_and_short_labels_are_one_row_per_screen() {
        let shell = ShellRust::default();
        assert_eq!(shell.screen_hints.len(), SCREENS.len() as isize);
        assert_eq!(shell.screen_short_labels.len(), SCREENS.len() as isize);
        assert_eq!(chrome::rail_hint("chat"), "^1");
    }
}
