//! E2.4 Kanban bridge — the QObject wiring the kanban engine into QML.
//!
//! Split mirrors T8/E1.2/E1.4/E2.2: ALL logic lives in the Qt-free engine
//! ([`crate::kanban`]); this file only binds engine snapshots to Qt
//! properties and forwards GUI-side commands. The board renders from the
//! card-locked PARALLEL QStringList properties (columns + a FLAT visible
//! card list with per-column start offsets, consumed by nested Repeaters)
//! — cxx-qt 0.10 has NO list-model surface (protocol-notes bridge
//! decision); collapse is engine state, applied before flattening.
//!
//! Secrets discipline: nothing here logs; ids travel engine-ward only.
//! Every QML-facing invokable carries an explicit `cxx_name` (cxx-qt 0.10
//! does NOT auto-camelCase — traced, repo rule).

use core::pin::Pin;
use cxx_qt::CxxQtType;
use cxx_qt_lib::{QString, QStringList};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::kanban::{KanbanEngine, KanbanEngineConfig, KanbanSnapshot};
use crate::kanban_boards;
use crate::kanban_inbox;
use crate::kanban_nav::{self as nav, NavCol, Sel};
use crate::kanban_prefs;
use crate::kanban_tabs;

/// Kanbansmoke verdict statics — consumed by main.rs after the event loop
/// exits (CRONSMOKE_* pattern). No secrets ever ride here.
pub static KANBANSMOKE_DONE: AtomicBool = AtomicBool::new(false);
pub static KANBANSMOKE_FAILED: AtomicBool = AtomicBool::new(false);
pub static KANBANSMOKE_REPORT: Mutex<String> = Mutex::new(String::new());

/// The bridge definition for the kanban QObject.
#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        /// A Qt Core UTF-16 string.
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qstringlist.h");
        /// A Qt Core list of strings (board/column/card rows into QML).
        type QStringList = cxx_qt_lib::QStringList;
    }

    extern "RustQt" {
        /// Kanban screen state + the engine handle (card E2.4).
        #[qobject]
        #[qml_element]
        // ── the boards switcher: parallel arrays ──
        #[qproperty(
            QStringList,
            board_ids,
            cxx_name = "boardIds",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            board_labels,
            cxx_name = "boardLabels",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            board_selected,
            cxx_name = "boardSelected",
            READ,
            NOTIFY = kanban_changed
        )]
        // ── t_83fc458a board tabs + overflow: the visible tabs (first
        // TAB_LIMIT boards once there are OVERFLOW_AT or more), the "…" tab
        // flag, and the filter popup's open state and matching boards. ──
        #[qproperty(
            QStringList,
            board_tab_ids,
            cxx_name = "boardTabIds",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            board_tab_labels,
            cxx_name = "boardTabLabels",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            board_tab_selected,
            cxx_name = "boardTabSelected",
            READ,
            NOTIFY = kanban_changed
        )]
        // t_beb2a1fe: the "…" tab (board chooser + filter) shows whenever
        // there is a board to choose; it is not tied to the board count.
        #[qproperty(bool, board_chooser, cxx_name = "boardChooser", READ, NOTIFY = kanban_changed)]
        // t_beb2a1fe: every board for the tab chooser (hidden ones too), with
        // the parallel "shown on the tab row" flag ("true"/"false").
        #[qproperty(QStringList, tab_chooser_ids, cxx_name = "tabChooserIds", READ, NOTIFY = kanban_changed)]
        #[qproperty(QStringList, tab_chooser_labels, cxx_name = "tabChooserLabels", READ, NOTIFY = kanban_changed)]
        #[qproperty(QStringList, tab_chooser_shown, cxx_name = "tabChooserShown", READ, NOTIFY = kanban_changed)]
        #[qproperty(bool, board_filter_open, cxx_name = "boardFilterOpen", READ, NOTIFY = kanban_changed)]
        #[qproperty(
            QStringList,
            board_filter_ids,
            cxx_name = "boardFilterIds",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            board_filter_labels,
            cxx_name = "boardFilterLabels",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            board_filter_selected,
            cxx_name = "boardFilterSelected",
            READ,
            NOTIFY = kanban_changed
        )]
        // ── t_5bc81ab7 Inbox: the open work of every board the settings
        // limit reads (one parallel array per row field), the settings list,
        // the read failure and the read-only flag of an Inbox-opened detail. ──
        #[qproperty(
            QStringList,
            inbox_ids,
            cxx_name = "inboxIds",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            inbox_board_slugs,
            cxx_name = "inboxBoardSlugs",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            inbox_board_labels,
            cxx_name = "inboxBoardLabels",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            inbox_short_ids,
            cxx_name = "inboxShortIds",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            inbox_titles,
            cxx_name = "inboxTitles",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            inbox_statuses,
            cxx_name = "inboxStatuses",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            inbox_assignees,
            cxx_name = "inboxAssignees",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            inbox_priorities,
            cxx_name = "inboxPriorities",
            READ,
            NOTIFY = kanban_changed
        )]
        // t_e7def01a: section headers ("" = no header), status tone slots,
        // and the line-3 link and age text, one entry per row.
        #[qproperty(
            QStringList,
            inbox_section_headers,
            cxx_name = "inboxSectionHeaders",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            inbox_status_slots,
            cxx_name = "inboxStatusSlots",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            inbox_links,
            cxx_name = "inboxLinks",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            inbox_times,
            cxx_name = "inboxTimes",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            inbox_settings_slugs,
            cxx_name = "inboxSettingsSlugs",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            inbox_settings_labels,
            cxx_name = "inboxSettingsLabels",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            inbox_settings_picked,
            cxx_name = "inboxSettingsPicked",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QString,
            inbox_error,
            cxx_name = "inboxError",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(bool, detail_readonly, cxx_name = "detailReadonly", READ, NOTIFY = kanban_changed)]
        #[qproperty(
            QString,
            selected_board_id,
            cxx_name = "selectedBoardId",
            READ,
            NOTIFY = kanban_changed
        )]
        // ── the column view: parallel arrays (the column Repeater) ──
        #[qproperty(
            QStringList,
            col_names,
            cxx_name = "colNames",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            col_headers,
            cxx_name = "colHeaders",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            col_slots,
            cxx_name = "colSlots",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            col_starts,
            cxx_name = "colStarts",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            col_visible,
            cxx_name = "colVisible",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            col_counts,
            cxx_name = "colCounts",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            col_collapsed,
            cxx_name = "colCollapsed",
            READ,
            NOTIFY = kanban_changed
        )]
        // ── the keyboard selection cursor (card Q3): the flat index of the
        // selected card (-1 = none) and its column (-1 = none). The cursor
        // itself lives in kanban_nav (Rust owns the logic; QML draws it). ──
        #[qproperty(
            i32,
            selected_flat,
            cxx_name = "selectedFlat",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            i32,
            selected_col,
            cxx_name = "selectedCol",
            READ,
            NOTIFY = kanban_changed
        )]
        // ── the FLAT visible cards (the card Repeater inside one) ──
        #[qproperty(
            QStringList,
            card_ids,
            cxx_name = "cardIds",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            card_short_ids,
            cxx_name = "cardShortIds",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            card_titles,
            cxx_name = "cardTitles",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            card_statuses,
            cxx_name = "cardStatuses",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            card_status_slots,
            cxx_name = "cardStatusSlots",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            card_summaries,
            cxx_name = "cardSummaries",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            card_assignees,
            cxx_name = "cardAssignees",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            card_priorities,
            cxx_name = "cardPriorities",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            card_progresses,
            cxx_name = "cardProgresses",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            card_comments,
            cxx_name = "cardComments",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            card_links,
            cxx_name = "cardLinks",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            card_warnings,
            cxx_name = "cardWarnings",
            READ,
            NOTIFY = kanban_changed
        )]
        // ── sync status (the chip: copy + theme slot) ──
        #[qproperty(
            QString,
            sync_status,
            cxx_name = "syncStatus",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QString,
            sync_slot,
            cxx_name = "syncSlot",
            READ,
            NOTIFY = kanban_changed
        )]
        // ── view state ──
        #[qproperty(bool, loading, READ, NOTIFY = kanban_changed)]
        #[qproperty(QString, error, READ, NOTIFY = kanban_changed)]
        #[qproperty(
            bool,
            error_auth_stale,
            cxx_name = "errorAuthStale",
            READ,
            NOTIFY = kanban_changed
        )]
        // ── completed board deliveries (the smoke's assertions) ──
        #[qproperty(i32, refresh_seq, cxx_name = "refreshSeq", READ, NOTIFY = kanban_changed)]
        // ── fixture introspection (kanbansmoke; secrets-free) ──
        #[qproperty(
            QString,
            tail_state,
            cxx_name = "tailState",
            READ,
            NOTIFY = kanban_changed
        )]
        // ── E2.5 task detail (the drill-in page; "" members hide) ──
        #[qproperty(bool, detail_open, cxx_name = "detailOpen", READ, NOTIFY = kanban_changed)]
        #[qproperty(bool, detail_busy, cxx_name = "detailBusy", READ, NOTIFY = kanban_changed)]
        #[qproperty(
            QString,
            detail_task_id,
            cxx_name = "detailTaskId",
            READ,
            NOTIFY = kanban_changed
        )]
        // t_d9c20e3c: the open task's worker session ("" hides the button).
        #[qproperty(
            QString,
            detail_worker_session,
            cxx_name = "detailWorkerSession",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QString,
            detail_title,
            cxx_name = "detailTitle",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(QString, detail_body, cxx_name = "detailBody", READ, NOTIFY = kanban_changed)]
        #[qproperty(
            QString,
            detail_status,
            cxx_name = "detailStatus",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QString,
            detail_status_slot,
            cxx_name = "detailStatusSlot",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QString,
            detail_assignee,
            cxx_name = "detailAssignee",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QString,
            detail_priority,
            cxx_name = "detailPriority",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(QString, detail_links, cxx_name = "detailLinks", READ, NOTIFY = kanban_changed)]
        #[qproperty(
            QString,
            detail_summary,
            cxx_name = "detailSummary",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QString,
            detail_result,
            cxx_name = "detailResult",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QString,
            detail_block_kind,
            cxx_name = "detailBlockKind",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QString,
            detail_recurrences,
            cxx_name = "detailRecurrences",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QString,
            detail_question,
            cxx_name = "detailQuestion",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QString,
            detail_failure,
            cxx_name = "detailFailure",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QString,
            detail_error,
            cxx_name = "detailError",
            READ,
            NOTIFY = kanban_changed
        )]
        // Comment/event rows: parallel vectors (comment authors+bodies,
        // event labels+details). Mobile comments/events render author/body
        // and label/detail rows only.
        #[qproperty(
            QStringList,
            detail_comment_authors,
            cxx_name = "detailCommentAuthors",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            detail_comment_bodies,
            cxx_name = "detailCommentBodies",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            detail_event_labels,
            cxx_name = "detailEventLabels",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            detail_event_details,
            cxx_name = "detailEventDetails",
            READ,
            NOTIFY = kanban_changed
        )]
        // The exposed actions for the DETAIL status (= the QML button
        // truth; parallel label + needsConfirm/needsSummary flags).
        #[qproperty(
            QStringList,
            detail_action_labels,
            cxx_name = "detailActionLabels",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            detail_action_needs_confirm,
            cxx_name = "detailActionNeedsConfirm",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QStringList,
            detail_action_needs_summary,
            cxx_name = "detailActionNeedsSummary",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(QString, detail_log, cxx_name = "detailLog", READ, NOTIFY = kanban_changed)]
        #[qproperty(
            QString,
            detail_log_state,
            cxx_name = "detailLogState",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QString,
            detail_log_hint,
            cxx_name = "detailLogHint",
            READ,
            NOTIFY = kanban_changed
        )]
        // t_4379e8a5: the maximized live log (closed = logMaximized false).
        #[qproperty(bool, log_maximized, cxx_name = "logMaximized", READ, NOTIFY = kanban_changed)]
        #[qproperty(bool, log_follow, cxx_name = "logFollow", READ, NOTIFY = kanban_changed)]
        #[qproperty(bool, log_full, cxx_name = "logFull", READ, NOTIFY = kanban_changed)]
        #[qproperty(QString, log_text, cxx_name = "logText", READ, NOTIFY = kanban_changed)]
        #[qproperty(i32, log_rev, cxx_name = "logRev", READ, NOTIFY = kanban_changed)]
        #[qproperty(QString, log_meta, cxx_name = "logMeta", READ, NOTIFY = kanban_changed)]
        #[qproperty(QString, log_note, cxx_name = "logNote", READ, NOTIFY = kanban_changed)]
        #[qproperty(i32, log_polls, cxx_name = "logPolls", READ, NOTIFY = kanban_changed)]
        // Fixture-only wire introspection ("" in real mode; E2.3
        // save_wire pattern).
        #[qproperty(
            QString,
            detail_action_wire,
            cxx_name = "detailActionWire",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            QString,
            detail_comment_wire,
            cxx_name = "detailCommentWire",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            i32,
            fixture_reloads,
            cxx_name = "fixtureReloads",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            i32,
            fixture_nudges,
            cxx_name = "fixtureNudges",
            READ,
            NOTIFY = kanban_changed
        )]
        #[qproperty(
            i32,
            fixture_events,
            cxx_name = "fixtureEvents",
            READ,
            NOTIFY = kanban_changed
        )]
        // ── kanbansmoke mode (the offscreen driver attaches on it) ──
        #[qproperty(bool, kanbansmoke, READ, NOTIFY = kanban_changed)]
        // t_dbe4f8c9: the "Open Inbox instead of the last board" switch
        // (Settings > Kanban). Off by default.
        #[qproperty(bool, open_inbox_on_launch, cxx_name = "openInboxOnLaunch", READ, NOTIFY = kanban_changed)]
        // t_dbe4f8c9: one-shot launch flag. The Kanban page shows the Inbox
        // when it turns true, then calls ackStartupInbox.
        #[qproperty(bool, startup_inbox, cxx_name = "startupInbox", READ, NOTIFY = kanban_changed)]
        type Kanban = super::KanbanRust;

        /// Shared property-change notification for every property above.
        #[qsignal]
        #[cxx_name = "kanbanChanged"]
        fn kanban_changed(self: Pin<&mut Self>);

        /// The kanbansmoke driver wrote its verdict; QML forwards this to
        /// `Qt.quit()` so main.rs can consume the `KANBANSMOKE_*` statics.
        #[qsignal]
        #[cxx_name = "kanbansmokeFinish"]
        fn kanbansmoke_finish(self: Pin<&mut Self>);

        /// Snapshot pump: drains engine snapshots onto the properties (a
        /// Timer calls it; all Qt mutations stay on the GUI thread).
        #[qinvokable]
        #[cxx_name = "pumpKanban"]
        fn pump_kanban(self: Pin<&mut Self>);

        /// Attach to a saved connection profile (empty id = the selected
        /// profile) + the full boards flow; secrets never cross here.
        #[qinvokable]
        #[cxx_name = "activate"]
        fn activate(self: Pin<&mut Self>, profile_id: &QString);

        /// Full boards flow (retry / manual refresh — mobile onRefresh).
        #[qinvokable]
        #[cxx_name = "refresh"]
        fn refresh(self: Pin<&mut Self>);

        /// Switch the active board (mobile selectBoard).
        #[qinvokable]
        #[cxx_name = "selectBoard"]
        fn select_board(self: Pin<&mut Self>, slug: &QString);

        /// t_5bc81ab7: re-read the Inbox (the tab opens and Refresh).
        #[qinvokable]
        #[cxx_name = "refreshInbox"]
        fn refresh_inbox(self: Pin<&mut Self>);

        /// t_5bc81ab7: pick or unpick a board in the Inbox settings list.
        #[qinvokable]
        #[cxx_name = "setInboxBoard"]
        fn set_inbox_board(self: Pin<&mut Self>, slug: &QString, on: bool);

        /// t_beb2a1fe: show (`shown = true`) or hide one board on the tab
        /// row. Refused for the last visible board (the chooser locks it).
        #[qinvokable]
        #[cxx_name = "setTabBoardShown"]
        fn set_tab_board_shown(self: Pin<&mut Self>, slug: &QString, shown: bool);

        /// t_beb2a1fe: re-read both saved settings from disk and apply them,
        /// as a fresh launch does (the kanbansmoke restart leg).
        #[qinvokable]
        #[cxx_name = "reloadKanbanPrefs"]
        fn reload_kanban_prefs(self: Pin<&mut Self>);

        /// t_dbe4f8c9: turn the "Open Inbox instead of the last board" switch
        /// on or off (saved to window.json at once).
        #[qinvokable]
        #[cxx_name = "setOpenInboxOnLaunch"]
        fn set_open_inbox_on_launch(self: Pin<&mut Self>, on: bool);

        /// t_dbe4f8c9: the page took the one-shot launch Inbox (clears startupInbox).
        #[qinvokable]
        #[cxx_name = "ackStartupInbox"]
        fn ack_startup_inbox(self: Pin<&mut Self>);

        /// t_5bc81ab7: open a task from the Inbox inline (its own board).
        #[qinvokable]
        #[cxx_name = "openInboxTask"]
        fn open_inbox_task(self: Pin<&mut Self>, task_id: &QString, board: &QString);

        /// t_83fc458a: Alt+1..4 (1-based) select a visible board tab; a key
        /// for a tab that is not shown does nothing.
        #[qinvokable]
        #[cxx_name = "selectBoardTab"]
        fn select_board_tab(self: Pin<&mut Self>, n: i32);

        /// t_83fc458a: open the board filter (Alt+F, the "…" tab) with an
        /// empty query.
        #[qinvokable]
        #[cxx_name = "openBoardFilter"]
        fn open_board_filter(self: Pin<&mut Self>);

        /// t_83fc458a: close the board filter (Esc, or after a commit).
        #[qinvokable]
        #[cxx_name = "closeBoardFilter"]
        fn close_board_filter(self: Pin<&mut Self>);

        /// t_83fc458a: the filter text changed (narrows the matching list).
        #[qinvokable]
        #[cxx_name = "setBoardFilterQuery"]
        fn set_board_filter_query(self: Pin<&mut Self>, query: &QString);

        /// t_83fc458a: Enter in the filter: select the top match and close.
        /// With no match the filter stays open.
        #[qinvokable]
        #[cxx_name = "boardFilterCommit"]
        fn board_filter_commit(self: Pin<&mut Self>);

        /// Toggle a column's collapse (engine state, no REST trip).
        #[qinvokable]
        #[cxx_name = "toggleCollapse"]
        fn toggle_collapse(self: Pin<&mut Self>, column: &QString);

        /// Keyboard cursor (card Q3): move the selected card by `dx` columns
        /// and `dy` rows (-1/0/1). With no selection, the first card.
        #[qinvokable]
        #[cxx_name = "moveSelection"]
        fn move_selection(self: Pin<&mut Self>, dx: i32, dy: i32);

        /// Keyboard cursor (card Q3): the first (`last == false`) or last
        /// card of the selected column (Home / End).
        #[qinvokable]
        #[cxx_name = "selectEdge"]
        fn select_edge(self: Pin<&mut Self>, last: bool);

        /// Mouse path (card Q3): select the card at a flat index (a click
        /// on a card selects it before it opens).
        #[qinvokable]
        #[cxx_name = "selectCard"]
        fn select_card(self: Pin<&mut Self>, flat: i32);

        /// --kanbansmoke only: the in-memory canned fixture (no sockets,
        /// no stores).
        #[qinvokable]
        #[cxx_name = "startKanbansmoke"]
        fn start_kanbansmoke(self: Pin<&mut Self>);

        /// Fixture-only: push three canned events batches (the burst
        /// coalescing leg); a no-op in real mode.
        #[qinvokable]
        #[cxx_name = "debugPushEvents"]
        fn debug_push_events(self: Pin<&mut Self>);

        /// Fixture-only: a canned close-1008 (BoardUnavailable + no
        /// reconnect); a no-op in real mode.
        #[qinvokable]
        #[cxx_name = "debugClose1008"]
        fn debug_close_1008(self: Pin<&mut Self>);

        /// ── E2.5 task detail + actions ──
        /// Open the drill-in detail (typed `get_task`, engine-own truth).
        #[qinvokable]
        #[cxx_name = "openTask"]
        fn open_task(self: Pin<&mut Self>, task_id: &QString);

        /// Pop the drill-in page (the board snapshot is untouched).
        #[qinvokable]
        #[cxx_name = "closeDetail"]
        fn close_detail(self: Pin<&mut Self>);

        /// The composer submit: comment POST, then detail re-fetch (no
        /// board reload, no nudge — mobile addComment parity).
        #[qinvokable]
        #[cxx_name = "submitComment"]
        fn submit_comment(self: Pin<&mut Self>, text: &QString);

        /// The FIRST-CLASS needs-input answer: comment POST then UNBLOCK
        /// (`{"status": "ready"}`), then board re-snapshot + detail
        /// re-fetch + nudge.
        #[qinvokable]
        #[cxx_name = "applyAnswer"]
        fn apply_answer(self: Pin<&mut Self>, text: &QString);

        /// A detail action button by ENGINE label; `summary` rides ONLY
        /// the Complete action (the dialog enforces non-blank).
        #[qinvokable]
        #[cxx_name = "applyAction"]
        fn apply_action(self: Pin<&mut Self>, action: &QString, summary: &QString);

        /// The log expander's deferred fetch (one tail per open).
        #[qinvokable]
        #[cxx_name = "loadTaskLog"]
        fn load_task_log(self: Pin<&mut Self>);

        /// t_4379e8a5: maximize the open detail's live log (follow on, one
        /// poll at once). The shell's Esc / the Back button closes it.
        #[qinvokable]
        #[cxx_name = "openTaskLog"]
        fn open_task_log(self: Pin<&mut Self>);

        /// Leave the maximized log: polling stops with it.
        #[qinvokable]
        #[cxx_name = "closeTaskLog"]
        fn close_task_log(self: Pin<&mut Self>);

        /// The follow timer's tick (dropped while a poll is already queued).
        #[qinvokable]
        #[cxx_name = "logTick"]
        fn log_tick(self: Pin<&mut Self>);

        /// Follow mode on/off (the QML timer runs only while it is on).
        #[qinvokable]
        #[cxx_name = "setLogFollow"]
        fn set_log_follow(self: Pin<&mut Self>, on: bool);

        /// "Load full log" (1 MiB tail) on, or back to the default 16 KiB tail.
        #[qinvokable]
        #[cxx_name = "setLogFull"]
        fn set_log_full(self: Pin<&mut Self>, full: bool);

        /// Drive one backstop tick NOW (the real task ticks every 60 s;
        /// the smoke drives the same handler deterministically).
        #[qinvokable]
        #[cxx_name = "debugPollTick"]
        fn debug_poll_tick(self: Pin<&mut Self>);

        /// Arm a dispatcher nudge (400 ms debounce; the fixture counts).
        #[qinvokable]
        #[cxx_name = "debugNudge"]
        fn debug_nudge(self: Pin<&mut Self>);

        /// Kanbansmoke driver's verdict (KanbanSmoke.qml; never called in
        /// normal runs). First call wins — a late watchdog cannot overwrite.
        #[qinvokable]
        #[cxx_name = "finishKanbansmoke"]
        fn finish_kanbansmoke(self: Pin<&mut Self>, failed: bool, report: &QString);
    }
}

/// Rust state behind the `Kanban` QObject. Property fields ARE the storage.
pub struct KanbanRust {
    board_ids: QStringList,
    board_labels: QStringList,
    board_selected: QStringList,
    selected_board_id: QString,
    /// t_83fc458a: every board as (slug, label, selected) in engine order; the
    /// tab and filter lists are derived from it by `publish_boards`.
    board_rows: Vec<(String, String, bool)>,
    inbox_ids: QStringList,
    inbox_board_slugs: QStringList,
    inbox_board_labels: QStringList,
    inbox_short_ids: QStringList,
    inbox_titles: QStringList,
    inbox_statuses: QStringList,
    inbox_assignees: QStringList,
    inbox_priorities: QStringList,
    inbox_section_headers: QStringList,
    inbox_status_slots: QStringList,
    inbox_links: QStringList,
    inbox_times: QStringList,
    inbox_settings_slugs: QStringList,
    inbox_settings_labels: QStringList,
    inbox_settings_picked: QStringList,
    inbox_error: QString,
    detail_readonly: bool,
    board_tab_ids: QStringList,
    board_tab_labels: QStringList,
    board_tab_selected: QStringList,
    board_chooser: bool,
    tab_chooser_ids: QStringList,
    tab_chooser_labels: QStringList,
    tab_chooser_shown: QStringList,
    board_filter_open: bool,
    /// t_dbe4f8c9: the launch switch, the remembered board (both saved in
    /// window.json), the first-load decision still pending, and the
    /// one-shot Inbox flag for the page.
    open_inbox_on_launch: bool,
    last_board: Option<String>,
    launch_pending: bool,
    startup_inbox: bool,
    board_filter_query: String,
    board_filter_ids: QStringList,
    board_filter_labels: QStringList,
    board_filter_selected: QStringList,
    col_names: QStringList,
    col_headers: QStringList,
    col_slots: QStringList,
    col_starts: QStringList,
    col_visible: QStringList,
    col_counts: QStringList,
    col_collapsed: QStringList,
    /// Keyboard cursor state (card Q3): the navigator's column layout, the
    /// selected card (column, row) and the published flat/column indices.
    nav_cols: Vec<NavCol>,
    nav_sel: Option<Sel>,
    selected_flat: i32,
    selected_col: i32,
    card_ids: QStringList,
    card_short_ids: QStringList,
    card_titles: QStringList,
    card_statuses: QStringList,
    card_status_slots: QStringList,
    card_summaries: QStringList,
    card_assignees: QStringList,
    card_priorities: QStringList,
    card_progresses: QStringList,
    card_comments: QStringList,
    card_links: QStringList,
    card_warnings: QStringList,
    sync_status: QString,
    sync_slot: QString,
    loading: bool,
    error: QString,
    error_auth_stale: bool,
    refresh_seq: i32,
    tail_state: QString,
    fixture_reloads: i32,
    fixture_nudges: i32,
    fixture_events: i32,
    detail_open: bool,
    detail_busy: bool,
    detail_task_id: QString,
    detail_worker_session: QString,
    detail_title: QString,
    detail_body: QString,
    detail_status: QString,
    detail_status_slot: QString,
    detail_assignee: QString,
    detail_priority: QString,
    detail_links: QString,
    detail_summary: QString,
    detail_result: QString,
    detail_block_kind: QString,
    detail_recurrences: QString,
    detail_question: QString,
    detail_failure: QString,
    detail_error: QString,
    detail_comment_authors: QStringList,
    detail_comment_bodies: QStringList,
    detail_event_labels: QStringList,
    detail_event_details: QStringList,
    detail_action_labels: QStringList,
    detail_action_needs_confirm: QStringList,
    detail_action_needs_summary: QStringList,
    detail_log: QString,
    detail_log_state: QString,
    detail_log_hint: QString,
    log_maximized: bool,
    log_follow: bool,
    log_full: bool,
    log_text: QString,
    log_rev: i32,
    log_meta: QString,
    log_note: QString,
    log_polls: i32,
    detail_action_wire: QString,
    detail_comment_wire: QString,
    kanbansmoke: bool,
    /// Owned kanban engine (tokio sidecar + mpsc snapshot endpoint).
    /// t_beb2a1fe: the board slugs hidden from the tab row (the owner's
    /// setting; never changes the Inbox).
    hidden_tabs: Vec<String>,
    /// t_beb2a1fe: the Inbox pick mirror (`None` = every board), saved with
    /// the tab setting. The engine applies the same rule on its side.
    inbox_limit: Option<Vec<String>>,
    /// Where the settings are saved (`None` in selftest: nothing is written).
    prefs_path: Option<std::path::PathBuf>,
    engine: KanbanEngine,
    /// Snapshot channel drained by `pump_kanban` on the GUI thread.
    engine_rx: Arc<Mutex<std::sync::mpsc::Receiver<KanbanSnapshot>>>,
}

impl Default for KanbanRust {
    fn default() -> Self {
        KanbanRust::with_engine_config(KanbanEngineConfig::default())
    }
}

impl KanbanRust {
    fn with_engine_config(cfg: KanbanEngineConfig) -> Self {
        let engine = KanbanEngine::with_config(cfg);
        let engine_rx = engine.receiver();
        // t_beb2a1fe: the saved Inbox pick and tab setting, read before the
        // first snapshot. Selftest never reads or writes the owner's file.
        let selftest = std::env::args().any(|arg| arg == "--selftest");
        let smoke = std::env::args().any(|arg| arg == "--kanbansmoke");
        let prefs_path = if selftest {
            None
        } else {
            kanban_prefs::default_path(smoke)
        };
        let prefs = prefs_path
            .as_deref()
            .map(kanban_prefs::load)
            .unwrap_or_default();
        engine.set_inbox_limit(prefs.inbox_boards.clone());
        // t_dbe4f8c9: the launch rule applies to the real app only. Kanbansmoke
        // keeps the first-board behaviour its steps were written against.
        let launch_pending = prefs_path.is_some() && !smoke;
        Self {
            board_ids: QStringList::default(),
            board_labels: QStringList::default(),
            board_selected: QStringList::default(),
            selected_board_id: QString::default(),
            board_rows: Vec::new(),
            inbox_ids: QStringList::default(),
            inbox_board_slugs: QStringList::default(),
            inbox_board_labels: QStringList::default(),
            inbox_short_ids: QStringList::default(),
            inbox_titles: QStringList::default(),
            inbox_statuses: QStringList::default(),
            inbox_assignees: QStringList::default(),
            inbox_priorities: QStringList::default(),
            inbox_section_headers: QStringList::default(),
            inbox_status_slots: QStringList::default(),
            inbox_links: QStringList::default(),
            inbox_times: QStringList::default(),
            inbox_settings_slugs: QStringList::default(),
            inbox_settings_labels: QStringList::default(),
            inbox_settings_picked: QStringList::default(),
            inbox_error: QString::default(),
            detail_readonly: false,
            board_tab_ids: QStringList::default(),
            board_tab_labels: QStringList::default(),
            board_tab_selected: QStringList::default(),
            board_chooser: false,
            open_inbox_on_launch: prefs.open_inbox_on_launch,
            last_board: prefs.last_board.clone(),
            launch_pending,
            startup_inbox: false,
            tab_chooser_ids: QStringList::default(),
            tab_chooser_labels: QStringList::default(),
            tab_chooser_shown: QStringList::default(),
            hidden_tabs: prefs.hidden_tabs.clone(),
            inbox_limit: prefs.inbox_boards.clone(),
            prefs_path,
            board_filter_open: false,
            board_filter_query: String::new(),
            board_filter_ids: QStringList::default(),
            board_filter_labels: QStringList::default(),
            board_filter_selected: QStringList::default(),
            col_names: QStringList::default(),
            col_headers: QStringList::default(),
            col_slots: QStringList::default(),
            col_starts: QStringList::default(),
            col_visible: QStringList::default(),
            col_counts: QStringList::default(),
            col_collapsed: QStringList::default(),
            nav_cols: Vec::new(),
            nav_sel: None,
            selected_flat: -1,
            selected_col: -1,
            card_ids: QStringList::default(),
            card_short_ids: QStringList::default(),
            card_titles: QStringList::default(),
            card_statuses: QStringList::default(),
            card_status_slots: QStringList::default(),
            card_summaries: QStringList::default(),
            card_assignees: QStringList::default(),
            card_priorities: QStringList::default(),
            card_progresses: QStringList::default(),
            card_comments: QStringList::default(),
            card_links: QStringList::default(),
            card_warnings: QStringList::default(),
            sync_status: QString::default(),
            sync_slot: QString::default(),
            loading: false,
            error: QString::default(),
            error_auth_stale: false,
            refresh_seq: 0,
            tail_state: QString::default(),
            fixture_reloads: 0,
            fixture_nudges: 0,
            fixture_events: 0,
            detail_open: false,
            detail_busy: false,
            detail_task_id: QString::default(),
            detail_worker_session: QString::default(),
            detail_title: QString::default(),
            detail_body: QString::default(),
            detail_status: QString::default(),
            detail_status_slot: QString::default(),
            detail_assignee: QString::default(),
            detail_priority: QString::default(),
            detail_links: QString::default(),
            detail_summary: QString::default(),
            detail_result: QString::default(),
            detail_block_kind: QString::default(),
            detail_recurrences: QString::default(),
            detail_question: QString::default(),
            detail_failure: QString::default(),
            detail_error: QString::default(),
            detail_comment_authors: QStringList::default(),
            detail_comment_bodies: QStringList::default(),
            detail_event_labels: QStringList::default(),
            detail_event_details: QStringList::default(),
            detail_action_labels: QStringList::default(),
            detail_action_needs_confirm: QStringList::default(),
            detail_action_needs_summary: QStringList::default(),
            detail_log: QString::default(),
            detail_log_state: QString::default(),
            detail_log_hint: QString::default(),
            log_maximized: false,
            log_follow: false,
            log_full: false,
            log_text: QString::default(),
            log_rev: 0,
            log_meta: QString::default(),
            log_note: QString::default(),
            log_polls: 0,
            detail_action_wire: QString::default(),
            detail_comment_wire: QString::default(),
            kanbansmoke: std::env::args().any(|arg| arg == "--kanbansmoke"),
            engine,
            engine_rx,
        }
    }
}

impl qobject::Kanban {
    // ── invokables ───────────────────────────────────────────────────────

    /// Drain queued engine snapshots onto the properties (newest wins —
    /// cumulative states collapse at the frame level, pump parity).
    pub fn pump_kanban(mut self: Pin<&mut Self>) {
        let newest = {
            let rx = self.as_ref().rust().engine_rx.clone();
            let guard = rx.lock().expect("kanban engine receiver mutex poisoned");
            let mut last: Option<KanbanSnapshot> = None;
            while let Ok(snapshot) = guard.try_recv() {
                last = Some(snapshot);
            }
            last
        };
        let Some(snapshot) = newest else {
            return;
        };
        self.as_mut().rust_set(|rust| {
            rust.board_ids = qsl_snap(snapshot.board_ids.clone());
            rust.board_labels = qsl_snap(snapshot.board_labels.clone());
            rust.board_selected = qsl_snap(snapshot.board_selected.clone());
            rust.selected_board_id = QString::from(snapshot.selected_board_id.as_str());
            rust.board_rows = snapshot
                .board_ids
                .iter()
                .zip(snapshot.board_labels.iter())
                .zip(snapshot.board_selected.iter())
                .map(|((id, label), sel)| (id.clone(), label.clone(), sel == "true"))
                .collect();
            publish_boards(rust);
            select_visible_fallback(rust);
            apply_launch(rust);
            publish_inbox(rust, &snapshot);
            rust.col_names = qsl_snap(snapshot.board.columns.iter().map(|c| c.name.clone()));
            rust.col_headers = qsl_snap(snapshot.board.columns.iter().map(|c| c.header.clone()));
            rust.col_slots = qsl_snap(snapshot.board.columns.iter().map(|c| c.slot.to_owned()));
            rust.col_starts = qsl_snap(snapshot.board.columns.iter().map(|c| c.start.to_string()));
            rust.col_visible =
                qsl_snap(snapshot.board.columns.iter().map(|c| c.visible.to_string()));
            rust.col_counts = qsl_snap(snapshot.board.columns.iter().map(|c| c.count.to_string()));
            rust.col_collapsed = qsl_snap(
                snapshot
                    .board
                    .columns
                    .iter()
                    .map(|c| c.collapsed.to_string()),
            );
            rust.nav_cols = snapshot
                .board
                .columns
                .iter()
                .map(|c| NavCol {
                    visible: c.visible,
                    start: c.start,
                    collapsed: c.collapsed,
                })
                .collect();
            // A reload or a collapse re-clamps the cursor onto a real card.
            rust.nav_sel = nav::clamp(&rust.nav_cols, rust.nav_sel);
            publish_selection(rust);
            rust.card_ids = qsl_snap(snapshot.board.cards.iter().map(|c| c.id.clone()));
            rust.card_short_ids = qsl_snap(snapshot.board.cards.iter().map(|c| c.short_id.clone()));
            rust.card_titles = qsl_snap(snapshot.board.cards.iter().map(|c| c.title.clone()));
            rust.card_statuses = qsl_snap(snapshot.board.cards.iter().map(|c| c.status.clone()));
            rust.card_status_slots = qsl_snap(
                snapshot
                    .board
                    .cards
                    .iter()
                    .map(|c| c.status_slot.to_owned()),
            );
            rust.card_summaries = qsl_snap(snapshot.board.cards.iter().map(|c| c.summary.clone()));
            rust.card_assignees = qsl_snap(snapshot.board.cards.iter().map(|c| c.assignee.clone()));
            rust.card_priorities =
                qsl_snap(snapshot.board.cards.iter().map(|c| c.priority.clone()));
            rust.card_progresses =
                qsl_snap(snapshot.board.cards.iter().map(|c| c.progress.clone()));
            rust.card_comments = qsl_snap(snapshot.board.cards.iter().map(|c| c.comments.clone()));
            rust.card_links = qsl_snap(snapshot.board.cards.iter().map(|c| c.links.clone()));
            rust.card_warnings = qsl_snap(snapshot.board.cards.iter().map(|c| c.warnings.clone()));
            rust.sync_status = QString::from(snapshot.sync_status);
            rust.sync_slot = QString::from(snapshot.sync_slot);
            rust.loading = snapshot.loading;
            rust.error = QString::from(snapshot.error.as_str());
            rust.error_auth_stale = snapshot.error_auth_stale;
            rust.refresh_seq = i32::try_from(snapshot.refresh_seq).unwrap_or(i32::MAX);
            rust.tail_state = QString::from(snapshot.tail_state.as_str());
            rust.fixture_reloads = i32::try_from(snapshot.fixture_reloads).unwrap_or(i32::MAX);
            rust.fixture_nudges = i32::try_from(snapshot.fixture_nudges).unwrap_or(i32::MAX);
            rust.fixture_events = i32::try_from(snapshot.fixture_events_seen).unwrap_or(i32::MAX);
            rust.detail_open = snapshot.detail_open;
            rust.detail_busy = snapshot.detail_busy;
            rust.detail_task_id = QString::from(snapshot.detail_task_id.as_str());
            rust.detail_worker_session = QString::from(snapshot.detail_worker_session.as_str());
            rust.detail_title = QString::from(snapshot.detail_title.as_str());
            rust.detail_body = QString::from(snapshot.detail_body.as_str());
            rust.detail_status = QString::from(snapshot.detail_status.as_str());
            rust.detail_status_slot = QString::from(snapshot.detail_status_slot);
            rust.detail_assignee = QString::from(snapshot.detail_assignee.as_str());
            rust.detail_priority = QString::from(snapshot.detail_priority.as_str());
            rust.detail_links = QString::from(snapshot.detail_links.as_str());
            rust.detail_summary = QString::from(snapshot.detail_summary.as_str());
            rust.detail_result = QString::from(snapshot.detail_result.as_str());
            rust.detail_block_kind = QString::from(snapshot.detail_block_kind.as_str());
            rust.detail_recurrences = QString::from(snapshot.detail_recurrences.as_str());
            rust.detail_question = QString::from(snapshot.detail_question.as_str());
            rust.detail_failure = QString::from(snapshot.detail_failure.as_str());
            rust.detail_error = QString::from(snapshot.detail_error.as_str());
            rust.detail_comment_authors = qsl_snap(
                snapshot
                    .detail_comments
                    .iter()
                    .map(|row| row.author.clone()),
            );
            rust.detail_comment_bodies =
                qsl_snap(snapshot.detail_comments.iter().map(|row| row.body.clone()));
            rust.detail_event_labels =
                qsl_snap(snapshot.detail_events.iter().map(|row| row.label.clone()));
            rust.detail_event_details =
                qsl_snap(snapshot.detail_events.iter().map(|row| row.detail.clone()));
            rust.detail_action_labels = qsl_snap(
                snapshot
                    .detail_actions
                    .iter()
                    .map(|action| action.label().to_owned()),
            );
            rust.detail_action_needs_confirm = qsl_snap(
                snapshot
                    .detail_actions
                    .iter()
                    .map(|action| action.needs_confirm().to_string()),
            );
            rust.detail_action_needs_summary = qsl_snap(
                snapshot
                    .detail_actions
                    .iter()
                    .map(|action| action.needs_summary().to_string()),
            );
            rust.detail_log = QString::from(snapshot.detail_log.as_str());
            rust.detail_log_state = QString::from(snapshot.detail_log_state.as_str());
            rust.detail_log_hint = QString::from(snapshot.detail_log_hint.as_str());
            let live = &snapshot.log_live;
            rust.log_maximized = live.open;
            rust.log_follow = live.follow;
            rust.log_full = live.full;
            rust.log_text = QString::from(live.text.as_str());
            rust.log_rev = live.rev;
            rust.log_meta = QString::from(live.meta.as_str());
            rust.log_note = QString::from(live.note.as_str());
            rust.log_polls = live.polls;
            rust.detail_action_wire = QString::from(snapshot.detail_action_wire.as_str());
            rust.detail_comment_wire = QString::from(snapshot.detail_comment_wire.as_str());
        });
        self.as_mut().kanban_changed();
    }

    pub fn activate(mut self: Pin<&mut Self>, profile_id: &QString) {
        self.as_ref()
            .rust()
            .engine
            .activate(&profile_id.to_string());
        self.as_mut().kanban_changed();
    }

    pub fn refresh(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.load();
        self.as_mut().kanban_changed();
    }

    pub fn refresh_inbox(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.refresh_inbox();
        self.as_mut().kanban_changed();
    }

    pub fn set_inbox_board(mut self: Pin<&mut Self>, slug: &QString, on: bool) {
        let slug = slug.to_string();
        let limit = {
            let pinned = self.as_ref();
            let rust = pinned.rust();
            let known = known_slugs(rust);
            let mut picked: Vec<String> = match &rust.inbox_limit {
                None => known.clone(),
                Some(limit) => limit.clone(),
            };
            picked.retain(|picked_slug| *picked_slug != slug);
            if on {
                picked.push(slug.clone());
            }
            kanban_inbox::normalised_limit(&known, picked)
        };
        self.as_ref().rust().engine.set_inbox_board(&slug, on);
        self.as_mut().rust_set(|rust| {
            rust.inbox_limit = limit;
            save_prefs(rust);
        });
        self.as_mut().kanban_changed();
    }

    pub fn set_tab_board_shown(mut self: Pin<&mut Self>, slug: &QString, shown: bool) {
        let next = {
            let pinned = self.as_ref();
            let rust = pinned.rust();
            kanban_tabs::set_shown(
                &known_slugs(rust),
                &rust.hidden_tabs,
                &slug.to_string(),
                shown,
            )
        };
        if let Some(hidden) = next {
            self.as_mut().rust_set(|rust| {
                rust.hidden_tabs = hidden;
                publish_boards(rust);
                select_visible_fallback(rust);
                save_prefs(rust);
            });
        }
        self.as_mut().kanban_changed();
    }

    /// t_dbe4f8c9: turn the launch switch on or off and save it.
    pub fn set_open_inbox_on_launch(mut self: Pin<&mut Self>, on: bool) {
        self.as_mut().rust_set(|rust| {
            rust.open_inbox_on_launch = on;
            save_prefs(rust);
        });
        self.as_mut().kanban_changed();
    }

    /// t_dbe4f8c9: the page took the one-shot launch Inbox.
    pub fn ack_startup_inbox(mut self: Pin<&mut Self>) {
        self.as_mut().rust_set(|rust| rust.startup_inbox = false);
        self.as_mut().kanban_changed();
    }

    pub fn reload_kanban_prefs(mut self: Pin<&mut Self>) {
        let prefs = {
            let pinned = self.as_ref();
            pinned
                .rust()
                .prefs_path
                .as_deref()
                .map(kanban_prefs::load)
                .unwrap_or_default()
        };
        self.as_ref()
            .rust()
            .engine
            .set_inbox_limit(prefs.inbox_boards.clone());
        self.as_mut().rust_set(|rust| {
            rust.open_inbox_on_launch = prefs.open_inbox_on_launch;
            rust.last_board = prefs.last_board.clone();
            rust.inbox_limit = prefs.inbox_boards;
            rust.hidden_tabs = prefs.hidden_tabs;
            publish_boards(rust);
            select_visible_fallback(rust);
        });
        self.as_mut().kanban_changed();
    }

    pub fn open_inbox_task(mut self: Pin<&mut Self>, task_id: &QString, board: &QString) {
        self.as_ref()
            .rust()
            .engine
            .open_inbox_task(&task_id.to_string(), &board.to_string());
        self.as_mut().kanban_changed();
    }

    pub fn select_board(mut self: Pin<&mut Self>, slug: &QString) {
        let slug = slug.to_string();
        self.as_ref().rust().engine.select_board(&slug);
        self.as_mut().rust_set(|rust| remember_board(rust, &slug));
        self.as_mut().kanban_changed();
    }

    /// t_83fc458a: Alt+N selects the Nth visible tab (1-based).
    pub fn select_board_tab(mut self: Pin<&mut Self>, n: i32) {
        let slug = {
            let pinned = self.as_ref();
            let rust = pinned.rust();
            let visible = visible_board_indices(rust);
            kanban_boards::tab_index_for_key(visible.len(), n)
                .and_then(|index| visible.get(index))
                .map(|&board| rust.board_rows[board].0.clone())
        };
        if let Some(slug) = slug {
            self.as_ref().rust().engine.select_board(&slug);
            self.as_mut().rust_set(|rust| remember_board(rust, &slug));
        }
        self.as_mut().kanban_changed();
    }

    pub fn open_board_filter(mut self: Pin<&mut Self>) {
        self.as_mut().rust_set(|rust| {
            rust.board_filter_open = true;
            rust.board_filter_query.clear();
            publish_boards(rust);
        });
        self.as_mut().kanban_changed();
    }

    pub fn close_board_filter(mut self: Pin<&mut Self>) {
        self.as_mut().rust_set(|rust| {
            rust.board_filter_open = false;
            publish_boards(rust);
        });
        self.as_mut().kanban_changed();
    }

    pub fn set_board_filter_query(mut self: Pin<&mut Self>, query: &QString) {
        self.as_mut().rust_set(|rust| {
            rust.board_filter_query = query.to_string();
            publish_boards(rust);
        });
        self.as_mut().kanban_changed();
    }

    pub fn board_filter_commit(mut self: Pin<&mut Self>) {
        let top = {
            let pinned = self.as_ref();
            let rust = pinned.rust();
            let visible = visible_board_indices(rust);
            kanban_boards::filter_indices(&visible_labels(rust), &rust.board_filter_query)
                .first()
                .map(|&hit| rust.board_rows[visible[hit]].0.clone())
        };
        if let Some(slug) = top {
            self.as_ref().rust().engine.select_board(&slug);
            self.as_mut().rust_set(|rust| {
                remember_board(rust, &slug);
                rust.board_filter_open = false;
                publish_boards(rust);
            });
        }
        self.as_mut().kanban_changed();
    }

    pub fn toggle_collapse(mut self: Pin<&mut Self>, column: &QString) {
        self.as_ref()
            .rust()
            .engine
            .toggle_collapse(&column.to_string());
        self.as_mut().kanban_changed();
    }

    pub fn move_selection(mut self: Pin<&mut Self>, dx: i32, dy: i32) {
        self.as_mut().rust_set(|rust| {
            rust.nav_sel = nav::move_by(&rust.nav_cols, rust.nav_sel, dx, dy);
            publish_selection(rust);
        });
        self.as_mut().kanban_changed();
    }

    pub fn select_edge(mut self: Pin<&mut Self>, last: bool) {
        self.as_mut().rust_set(|rust| {
            rust.nav_sel = nav::edge(&rust.nav_cols, rust.nav_sel, last);
            publish_selection(rust);
        });
        self.as_mut().kanban_changed();
    }

    pub fn select_card(mut self: Pin<&mut Self>, flat: i32) {
        self.as_mut().rust_set(|rust| {
            if let Some(sel) = nav::from_flat(&rust.nav_cols, flat) {
                rust.nav_sel = Some(sel);
            }
            publish_selection(rust);
        });
        self.as_mut().kanban_changed();
    }

    pub fn start_kanbansmoke(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.start_fixture();
        self.as_mut().kanban_changed();
    }

    pub fn debug_push_events(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.debug_push_events();
        self.as_mut().kanban_changed();
    }

    pub fn debug_close_1008(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.debug_close_1008();
        self.as_mut().kanban_changed();
    }

    pub fn debug_poll_tick(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.debug_poll_tick();
        self.as_mut().kanban_changed();
    }

    pub fn debug_nudge(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.nudge();
        self.as_mut().kanban_changed();
    }

    // ── E2.5 task detail + actions ───────────────────────────────────────

    pub fn open_task(mut self: Pin<&mut Self>, task_id: &QString) {
        self.as_ref().rust().engine.open_task(&task_id.to_string());
        self.as_mut().kanban_changed();
    }

    pub fn close_detail(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.close_detail();
        self.as_mut().kanban_changed();
    }

    pub fn submit_comment(mut self: Pin<&mut Self>, text: &QString) {
        self.as_ref()
            .rust()
            .engine
            .submit_comment(&text.to_string());
        self.as_mut().kanban_changed();
    }

    pub fn apply_answer(mut self: Pin<&mut Self>, text: &QString) {
        self.as_ref().rust().engine.apply_answer(&text.to_string());
        self.as_mut().kanban_changed();
    }

    pub fn apply_action(mut self: Pin<&mut Self>, action: &QString, summary: &QString) {
        self.as_ref()
            .rust()
            .engine
            .apply_action(&action.to_string(), &summary.to_string());
        self.as_mut().kanban_changed();
    }

    pub fn load_task_log(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.fetch_task_log();
        self.as_mut().kanban_changed();
    }

    pub fn open_task_log(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.open_task_log();
        self.as_mut().kanban_changed();
    }

    pub fn close_task_log(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.close_task_log();
        self.as_mut().kanban_changed();
    }

    pub fn log_tick(self: Pin<&mut Self>) {
        self.as_ref().rust().engine.tick_task_log();
    }

    pub fn set_log_follow(mut self: Pin<&mut Self>, on: bool) {
        self.as_ref().rust().engine.set_task_log_follow(on);
        self.as_mut().kanban_changed();
    }

    pub fn set_log_full(mut self: Pin<&mut Self>, full: bool) {
        self.as_ref().rust().engine.set_task_log_full(full);
        self.as_mut().kanban_changed();
    }

    pub fn finish_kanbansmoke(mut self: Pin<&mut Self>, failed: bool, report: &QString) {
        // First verdict wins (selftest/cronsmoke precedent).
        if KANBANSMOKE_DONE.swap(true, Ordering::SeqCst) {
            return;
        }
        *KANBANSMOKE_REPORT
            .lock()
            .expect("kanbansmoke report poisoned") = report.to_string();
        KANBANSMOKE_FAILED.store(failed, Ordering::SeqCst);
        self.as_mut().kanbansmoke_finish();
    }

    // ── helper (GUI thread only) ─────────────────────────────────────────

    /// Mutate the Rust state through the pinned wrapper in one borrow.
    fn rust_set(mut self: Pin<&mut Self>, f: impl FnOnce(&mut KanbanRust)) {
        // See chat_bridge.rs: KanbanRust is a plain data struct (Unpin);
        // the pinned cxx-qt wrapper yields &mut for the closure.
        f(self.as_mut().rust_mut().get_mut());
    }
}

fn qsl_snap(items: impl IntoIterator<Item = String>) -> QStringList {
    items.into_iter().map(QString::from).collect()
}

/// t_83fc458a: the board labels in engine order (the filter's haystack).
/// t_beb2a1fe: the labels of the boards on the tab row (hidden tabs excluded).
fn visible_labels(rust: &KanbanRust) -> Vec<String> {
    visible_board_indices(rust)
        .into_iter()
        .map(|index| rust.board_rows[index].1.clone())
        .collect()
}

/// t_beb2a1fe: the engine-order slugs of every board (the known set).
fn known_slugs(rust: &KanbanRust) -> Vec<String> {
    rust.board_rows.iter().map(|row| row.0.clone()).collect()
}

/// t_beb2a1fe: the board indices whose tab is shown, in engine order.
fn visible_board_indices(rust: &KanbanRust) -> Vec<usize> {
    kanban_tabs::visible_indices(&known_slugs(rust), &rust.hidden_tabs)
}

/// t_beb2a1fe: the selected board is off the tab row: select the first
/// visible tab board. The Inbox view is not changed by this.
fn select_visible_fallback(rust: &KanbanRust) {
    let known = known_slugs(rust);
    let selected = rust.selected_board_id.to_string();
    if let Some(slug) = kanban_tabs::fallback_slug(&known, &rust.hidden_tabs, &selected) {
        rust.engine.select_board(slug);
    }
}

/// t_dbe4f8c9: the board the owner switched to. Saved at once; an empty
/// slug or the same board again writes nothing.
fn remember_board(rust: &mut KanbanRust, slug: &str) {
    if slug.is_empty() || rust.last_board.as_deref() == Some(slug) {
        return;
    }
    rust.last_board = Some(slug.to_owned());
    save_prefs(rust);
}

/// t_dbe4f8c9: the first load that lists boards decides the launch view, once.
/// A remembered board is selected; otherwise the Inbox flag goes to the page.
fn apply_launch(rust: &mut KanbanRust) {
    if !rust.launch_pending || rust.board_rows.is_empty() {
        return;
    }
    rust.launch_pending = false;
    let prefs = kanban_prefs::KanbanPrefs {
        inbox_boards: None,
        hidden_tabs: rust.hidden_tabs.clone(),
        last_board: rust.last_board.clone(),
        open_inbox_on_launch: rust.open_inbox_on_launch,
    };
    match kanban_prefs::launch_view(&prefs, &known_slugs(rust)) {
        kanban_prefs::LaunchView::Inbox => rust.startup_inbox = true,
        kanban_prefs::LaunchView::Board(slug) => {
            if rust.selected_board_id.to_string() != slug {
                rust.engine.select_board(&slug);
            }
        }
    }
}

/// t_beb2a1fe: write both settings (never the secrets; slugs only).
fn save_prefs(rust: &KanbanRust) {
    let Some(path) = rust.prefs_path.as_ref() else {
        return;
    };
    let prefs = kanban_prefs::KanbanPrefs {
        inbox_boards: rust.inbox_limit.clone(),
        hidden_tabs: rust.hidden_tabs.clone(),
        last_board: rust.last_board.clone(),
        open_inbox_on_launch: rust.open_inbox_on_launch,
    };
    if let Err(err) = kanban_prefs::save(path, &prefs) {
        eprintln!("kanban settings not saved to {}: {err}", path.display());
    }
}

/// t_83fc458a / t_beb2a1fe: derive the tab row (visible boards, first
/// `visible_tabs` of them), the "…" chooser flag, the chooser list (every
/// board) and the filter's matching list (visible boards only).
fn publish_boards(rust: &mut KanbanRust) {
    // t_beb2a1fe: once the engine has boards, drop the saved slugs of boards
    // that are gone (both settings), keeping one tab visible.
    let known = known_slugs(rust);
    if !known.is_empty() {
        rust.hidden_tabs = kanban_tabs::normalised_hidden(&known, &rust.hidden_tabs);
        if let Some(limit) = rust.inbox_limit.take() {
            rust.inbox_limit = kanban_inbox::normalised_limit(&known, limit);
        }
    }
    let total = rust.board_rows.len();
    let visible = visible_board_indices(rust);
    let shown = kanban_boards::visible_tabs(visible.len());
    let tabs: Vec<usize> = visible.iter().copied().take(shown).collect();
    rust.board_tab_ids = qsl_snap(tabs.iter().map(|&i| rust.board_rows[i].0.clone()));
    rust.board_tab_labels = qsl_snap(tabs.iter().map(|&i| rust.board_rows[i].1.clone()));
    rust.board_tab_selected = qsl_snap(tabs.iter().map(|&i| rust.board_rows[i].2.to_string()));
    rust.board_chooser = kanban_boards::has_chooser(total);
    rust.tab_chooser_ids = qsl_snap(rust.board_rows.iter().map(|row| row.0.clone()));
    rust.tab_chooser_labels = qsl_snap(rust.board_rows.iter().map(|row| row.1.clone()));
    rust.tab_chooser_shown = qsl_snap(
        rust.board_rows
            .iter()
            .map(|row| (!rust.hidden_tabs.contains(&row.0)).to_string()),
    );
    let labels = visible_labels(rust);
    let hits: Vec<usize> = kanban_boards::filter_indices(&labels, &rust.board_filter_query)
        .into_iter()
        .map(|hit| visible[hit])
        .collect();
    rust.board_filter_ids = qsl_snap(hits.iter().map(|&i| rust.board_rows[i].0.clone()));
    rust.board_filter_labels = qsl_snap(hits.iter().map(|&i| rust.board_rows[i].1.clone()));
    rust.board_filter_selected = qsl_snap(hits.iter().map(|&i| rust.board_rows[i].2.to_string()));
}

/// t_5bc81ab7: publish the Inbox rows, the settings list and the read flags.
fn publish_inbox(rust: &mut KanbanRust, snapshot: &KanbanSnapshot) {
    let rows = &snapshot.inbox;
    rust.inbox_ids = qsl_snap(rows.iter().map(|r| r.card.id.clone()));
    rust.inbox_board_slugs = qsl_snap(rows.iter().map(|r| r.board_slug.clone()));
    rust.inbox_board_labels = qsl_snap(rows.iter().map(|r| r.board_label.clone()));
    rust.inbox_short_ids = qsl_snap(rows.iter().map(|r| r.card.short_id.clone()));
    rust.inbox_titles = qsl_snap(rows.iter().map(|r| r.card.title.clone()));
    rust.inbox_statuses = qsl_snap(rows.iter().map(|r| r.card.status.clone()));
    rust.inbox_assignees = qsl_snap(rows.iter().map(|r| r.card.assignee.clone()));
    rust.inbox_priorities = qsl_snap(rows.iter().map(|r| r.card.priority.clone()));
    rust.inbox_section_headers = qsl_snap(rows.iter().map(|r| r.section_header.clone()));
    rust.inbox_status_slots = qsl_snap(rows.iter().map(|r| r.card.status_slot.to_owned()));
    rust.inbox_links = qsl_snap(rows.iter().map(|r| r.links.clone()));
    rust.inbox_times = qsl_snap(rows.iter().map(|r| r.times.clone()));
    let settings = &snapshot.inbox_settings;
    rust.inbox_settings_slugs = qsl_snap(settings.iter().map(|s| s.0.clone()));
    rust.inbox_settings_labels = qsl_snap(settings.iter().map(|s| s.1.clone()));
    rust.inbox_settings_picked = qsl_snap(settings.iter().map(|s| s.2.to_string()));
    rust.inbox_error = QString::from(snapshot.inbox_error.as_str());
    rust.detail_readonly = snapshot.detail_readonly;
}

/// Publish the cursor as the flat/column indices QML draws from.
fn publish_selection(rust: &mut KanbanRust) {
    rust.selected_flat = nav::flat_index(&rust.nav_cols, rust.nav_sel);
    rust.selected_col = rust.nav_sel.map_or(-1, |sel| sel.col as i32);
}
