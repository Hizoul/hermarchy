//! E1.2 Sessions bridge — the QObject wiring the sessions engine into QML.
//!
//! Split mirrors T8: ALL logic lives in the Qt-free engine
//! ([`crate::sessions`]); this file only binds engine snapshots to Qt
//! properties and forwards GUI-side commands. The list model renders from
//! the card-locked PARALLEL QStringList properties (`rowIds` + per-row
//! companion arrays consumed by a Repeater) — cxx-qt 0.10 has NO list-model
//! surface (protocol-notes bridge decision).
//!
//! Secrets discipline: nothing here logs; the search text goes straight
//! into the engine (pure view filter, engine-side), never anywhere else.
//!
//! NOTE (locked architecture): the open→chat handoff is NOT on this
//! bridge — SessionsScreen.qml calls the Chat bridge's EXISTING
//! `openSession` invokable with the chosen STORED row id (one resume wire,
//! protocol-notes).

use core::pin::Pin;
use cxx_qt::CxxQtType;
use cxx_qt_lib::{QString, QStringList};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::sessions::{SessionsEngine, SessionsEngineConfig, SessionsSnapshot};

/// Sessionsmoke verdict statics — consumed by main.rs after the event loop
/// exits (CHATSMOKE_* pattern). No secrets ever ride here.
pub static SESSIONSMOKE_DONE: AtomicBool = AtomicBool::new(false);
pub static SESSIONSMOKE_FAILED: AtomicBool = AtomicBool::new(false);
pub static SESSIONSMOKE_REPORT: Mutex<String> = Mutex::new(String::new());

/// The bridge definition for the sessions QObject.
#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        /// A Qt Core UTF-16 string.
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qstringlist.h");
        /// A Qt Core list of strings (session rows into QML).
        type QStringList = cxx_qt_lib::QStringList;
    }

    extern "RustQt" {
        /// Sessions screen state + the engine handle (card E1.2).
        #[qobject]
        #[qml_element]
        // ── the filtered row view: parallel arrays (Repeater model) ──
        #[qproperty(QStringList, row_ids, cxx_name = "rowIds", READ, NOTIFY = sessions_changed)]
        #[qproperty(
            QStringList,
            row_titles,
            cxx_name = "rowTitles",
            READ,
            NOTIFY = sessions_changed
        )]
        #[qproperty(
            QStringList,
            row_previews,
            cxx_name = "rowPreviews",
            READ,
            NOTIFY = sessions_changed
        )]
        #[qproperty(QStringList, row_ages, cxx_name = "rowAges", READ, NOTIFY = sessions_changed)]
        #[qproperty(
            QStringList,
            row_counts,
            cxx_name = "rowCounts",
            READ,
            NOTIFY = sessions_changed
        )]
        #[qproperty(
            QStringList,
            row_sources,
            cxx_name = "rowSources",
            READ,
            NOTIFY = sessions_changed
        )]
        #[qproperty(
            QStringList,
            row_chips,
            cxx_name = "rowChips",
            READ,
            NOTIFY = sessions_changed
        )]
        #[qproperty(
            QStringList,
            chip_slots,
            cxx_name = "chipSlots",
            READ,
            NOTIFY = sessions_changed
        )]
        // Live subagent / background badges (subagent.roster, mobile #387).
        #[qproperty(
            QStringList,
            row_subagents,
            cxx_name = "rowSubagents",
            READ,
            NOTIFY = sessions_changed
        )]
        #[qproperty(
            QStringList,
            row_background,
            cxx_name = "rowBackground",
            READ,
            NOTIFY = sessions_changed
        )]
        // ── view state ──
        #[qproperty(QString, search_query, cxx_name = "searchQuery", READ, NOTIFY = sessions_changed)]
        #[qproperty(bool, has_more, cxx_name = "hasMore", READ, NOTIFY = sessions_changed)]
        #[qproperty(bool, loading, READ, NOTIFY = sessions_changed)]
        #[qproperty(bool, loading_more, cxx_name = "loadingMore", READ, NOTIFY = sessions_changed)]
        // ── gateway + error surface (stale flag drives the connect route) ──
        #[qproperty(QString, gateway_label, cxx_name = "gatewayLabel", READ, NOTIFY = sessions_changed)]
        #[qproperty(QString, error, READ, NOTIFY = sessions_changed)]
        #[qproperty(
            bool,
            error_auth_stale,
            cxx_name = "errorAuthStale",
            READ,
            NOTIFY = sessions_changed
        )]
        // ── completed list refreshes (the smoke's relist assertion) ──
        #[qproperty(i32, refresh_seq, cxx_name = "refreshSeq", READ, NOTIFY = sessions_changed)]
        // ── sessionsmoke mode (the offscreen driver attaches on it) ──
        #[qproperty(bool, sessionsmoke, READ, NOTIFY = sessions_changed)]
        type Sessions = super::SessionsRust;

        /// Shared property-change notification for every property above.
        #[qsignal]
        #[cxx_name = "sessionsChanged"]
        fn sessions_changed(self: Pin<&mut Self>);

        /// The sessionsmoke driver wrote its verdict; QML forwards this to
        /// `Qt.quit()` so main.rs can consume the `SESSIONSMOKE_*` statics.
        #[qsignal]
        #[cxx_name = "sessionsmokeFinish"]
        fn sessionsmoke_finish(self: Pin<&mut Self>);

        /// Snapshot pump: drains engine snapshots onto the properties (the
        /// main.qml / smoke Timer calls it; all Qt mutations stay on the
        /// GUI thread).
        #[qinvokable]
        #[cxx_name = "pumpSessions"]
        fn pump_sessions(self: Pin<&mut Self>);

        /// Attach to a saved connection profile (empty id = the selected
        /// profile; secrets never cross this boundary).
        #[qinvokable]
        // Repo rule: every QML-facing invokable carries an explicit
        // cxx_name (T10 traced — no auto camelCase in cxx-qt 0.10).
        #[cxx_name = "activate"]
        fn activate(self: Pin<&mut Self>, profile_id: &QString);

        /// Fresh list (explicit retry / screen visit).
        #[qinvokable]
        #[cxx_name = "refresh"]
        fn refresh(self: Pin<&mut Self>);

        /// Grow the paging window (50 → 200) and re-fetch.
        #[qinvokable]
        #[cxx_name = "showMore"]
        fn show_more(self: Pin<&mut Self>);

        /// Set the client-side search filter (pure view change).
        #[qinvokable]
        #[cxx_name = "setSearch"]
        fn set_search(self: Pin<&mut Self>, query: &QString);

        /// Clear the search filter outright.
        #[qinvokable]
        #[cxx_name = "clearSearch"]
        fn clear_search(self: Pin<&mut Self>);

        /// 60 s age re-render tick (mobile AGE_TICK_MS parity).
        #[qinvokable]
        #[cxx_name = "tickAges"]
        fn tick_ages(self: Pin<&mut Self>);

        /// --sessionsmoke only: canned fixture gateway, in-memory (no
        /// sockets, no stores).
        #[qinvokable]
        #[cxx_name = "startSessionsmoke"]
        fn start_sessionsmoke(self: Pin<&mut Self>);

        /// Sessionsmoke driver's verdict (SessionsSmoke.qml; never called
        /// in normal runs). First call wins — a late watchdog cannot
        /// overwrite.
        #[qinvokable]
        #[cxx_name = "finishSessionsmoke"]
        fn finish_sessionsmoke(self: Pin<&mut Self>, failed: bool, report: &QString);
    }
}

/// Rust state behind the `Sessions` QObject. Property fields ARE the
/// storage.
pub struct SessionsRust {
    row_ids: QStringList,
    row_titles: QStringList,
    row_previews: QStringList,
    row_ages: QStringList,
    row_counts: QStringList,
    row_sources: QStringList,
    row_chips: QStringList,
    chip_slots: QStringList,
    row_subagents: QStringList,
    row_background: QStringList,
    search_query: QString,
    has_more: bool,
    loading: bool,
    loading_more: bool,
    gateway_label: QString,
    error: QString,
    error_auth_stale: bool,
    refresh_seq: i32,
    sessionsmoke: bool,
    /// Owned sessions engine (tokio sidecar + mpsc snapshot endpoint).
    engine: SessionsEngine,
    /// Snapshot channel drained by `pump_sessions` on the GUI thread.
    engine_rx: Arc<Mutex<std::sync::mpsc::Receiver<SessionsSnapshot>>>,
}

impl Default for SessionsRust {
    fn default() -> Self {
        SessionsRust::with_engine_config(SessionsEngineConfig::default())
    }
}

impl SessionsRust {
    fn with_engine_config(cfg: SessionsEngineConfig) -> Self {
        let engine = SessionsEngine::with_config(cfg);
        let engine_rx = engine.receiver();
        Self {
            row_ids: QStringList::default(),
            row_titles: QStringList::default(),
            row_previews: QStringList::default(),
            row_ages: QStringList::default(),
            row_counts: QStringList::default(),
            row_sources: QStringList::default(),
            row_chips: QStringList::default(),
            chip_slots: QStringList::default(),
            row_subagents: QStringList::default(),
            row_background: QStringList::default(),
            search_query: QString::default(),
            has_more: false,
            loading: false,
            loading_more: false,
            // The initial gateway label matches the engine's own start
            // value (EngineTask::gateway_label init).
            gateway_label: QString::from("disconnected"),
            error: QString::default(),
            error_auth_stale: false,
            refresh_seq: 0,
            sessionsmoke: std::env::args().any(|arg| arg == "--sessionsmoke"),
            engine,
            engine_rx,
        }
    }
}

impl qobject::Sessions {
    // ── invokables ───────────────────────────────────────────────────────

    /// Drain queued engine snapshots onto the properties (newest wins —
    /// cumulative states collapse at the frame level, chat pump parity).
    pub fn pump_sessions(mut self: Pin<&mut Self>) {
        let newest = {
            let rx = self.as_ref().rust().engine_rx.clone();
            let guard = rx.lock().expect("sessions engine receiver mutex poisoned");
            let mut last: Option<SessionsSnapshot> = None;
            while let Ok(snapshot) = guard.try_recv() {
                last = Some(snapshot);
            }
            last
        };
        let Some(snapshot) = newest else {
            return;
        };
        self.as_mut().rust_set(|rust| {
            rust.row_ids = qsl_snap(snapshot.rows.iter().map(|r| r.id.clone()));
            rust.row_titles = qsl_snap(snapshot.rows.iter().map(|r| r.title.clone()));
            rust.row_previews = qsl_snap(snapshot.rows.iter().map(|r| r.preview.clone()));
            rust.row_ages = qsl_snap(snapshot.ages.iter().cloned());
            rust.row_counts = qsl_snap(snapshot.counts.iter().cloned());
            rust.row_sources = qsl_snap(snapshot.sources.iter().cloned());
            rust.row_chips = qsl_snap(snapshot.chips.iter().map(|c| (*c).to_string()));
            rust.chip_slots = qsl_snap(snapshot.chip_slots.iter().map(|c| (*c).to_string()));
            rust.row_subagents = qsl_snap(snapshot.subagents.iter().cloned());
            rust.row_background = qsl_snap(snapshot.background.iter().cloned());
            rust.search_query = QString::from(snapshot.search_query.as_str());
            rust.has_more = snapshot.has_more;
            rust.loading = snapshot.loading;
            rust.loading_more = snapshot.loading_more;
            rust.gateway_label = QString::from(snapshot.gateway_label);
            rust.error = QString::from(snapshot.error.as_str());
            rust.error_auth_stale = snapshot.error_auth_stale;
            rust.refresh_seq = i32::try_from(snapshot.refresh_seq).unwrap_or(i32::MAX);
        });
        self.as_mut().sessions_changed();
    }

    pub fn activate(mut self: Pin<&mut Self>, profile_id: &QString) {
        self.as_ref()
            .rust()
            .engine
            .activate(&profile_id.to_string());
        self.as_mut().sessions_changed();
    }

    pub fn refresh(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.refresh();
        self.as_mut().sessions_changed();
    }

    pub fn show_more(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.show_more();
        self.as_mut().sessions_changed();
    }

    pub fn set_search(mut self: Pin<&mut Self>, query: &QString) {
        self.as_ref().rust().engine.set_search(&query.to_string());
        self.as_mut().sessions_changed();
    }

    pub fn clear_search(mut self: Pin<&mut Self>) {
        self.as_mut().rust_set(|rust| rust.engine.set_search(""));
        self.as_mut().sessions_changed();
    }

    pub fn tick_ages(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.tick_ages();
        self.as_mut().sessions_changed();
    }

    pub fn start_sessionsmoke(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.start_fixture();
        self.as_mut().sessions_changed();
    }

    pub fn finish_sessionsmoke(mut self: Pin<&mut Self>, failed: bool, report: &QString) {
        // First verdict wins (selftest/chatsmoke precedent).
        if SESSIONSMOKE_DONE.swap(true, Ordering::SeqCst) {
            return;
        }
        *SESSIONSMOKE_REPORT
            .lock()
            .expect("sessionsmoke report poisoned") = report.to_string();
        SESSIONSMOKE_FAILED.store(failed, Ordering::SeqCst);
        self.as_mut().sessionsmoke_finish();
    }

    // ── helper (GUI thread only) ─────────────────────────────────────────

    /// Mutate the Rust state through the pinned wrapper in one borrow.
    fn rust_set(mut self: Pin<&mut Self>, f: impl FnOnce(&mut SessionsRust)) {
        // See chat_bridge.rs: SessionsRust is a plain data struct (Unpin);
        // the pinned cxx-qt wrapper yields &mut for the closure.
        f(self.as_mut().rust_mut().get_mut());
    }
}

fn qsl_snap(items: impl IntoIterator<Item = String>) -> QStringList {
    items.into_iter().map(QString::from).collect()
}
