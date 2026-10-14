//! E1.4 Logs bridge — the QObject wiring the logs engine into QML.
//!
//! Split mirrors T8/E1.2: ALL logic lives in the Qt-free engine
//! ([`crate::logs`]); this file only binds engine snapshots to Qt
//! properties and forwards GUI-side commands. The tail renders from the
//! card-locked parallel QStringList property (`rowLines`) — cxx-qt 0.10
//! has NO list-model surface (protocol-notes bridge decision).
//!
//! Poll cadence (locked architecture): the QML Timer owns the 5 s tick —
//! `interval: logs.pollIntervalMs, running: logs.autoRefresh` — whose
//! onTriggered calls the SAME `refresh` op the manual retry sends. The
//! engine owns no timers and no sockets.
//!
//! Secrets discipline: nothing here logs; the search text goes straight
//! into the engine (pure view filter), never anywhere else.

use core::pin::Pin;
use cxx_qt::CxxQtType;
use cxx_qt_lib::{QString, QStringList};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::logs::{LogsEngine, LogsEngineConfig, LogsSnapshot, POLL_INTERVAL_MS};

/// Logssmoke verdict statics — consumed by main.rs after the event loop
/// exits (SESSIONSMOKE_* pattern). No secrets ever ride here.
pub static LOGSSMOKE_DONE: AtomicBool = AtomicBool::new(false);
pub static LOGSSMOKE_FAILED: AtomicBool = AtomicBool::new(false);
pub static LOGSSMOKE_REPORT: Mutex<String> = Mutex::new(String::new());

/// The bridge definition for the logs QObject.
#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        /// A Qt Core UTF-16 string.
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qstringlist.h");
        /// A Qt Core list of strings (the log tail into QML).
        type QStringList = cxx_qt_lib::QStringList;
    }

    extern "RustQt" {
        /// Logs screen state + the engine handle (card E1.4).
        #[qobject]
        #[qml_element]
        // ── the tail (wire order, newest last) ──
        #[qproperty(QStringList, row_lines, cxx_name = "rowLines", READ, NOTIFY = logs_changed)]
        // ── the server-side filters (the chips' single truth) ──
        #[qproperty(
            QString,
            filter_file,
            cxx_name = "filterFile",
            READ,
            NOTIFY = logs_changed
        )]
        #[qproperty(
            QString,
            filter_level,
            cxx_name = "filterLevel",
            READ,
            NOTIFY = logs_changed
        )]
        #[qproperty(
            QString,
            filter_component,
            cxx_name = "filterComponent",
            READ,
            NOTIFY = logs_changed
        )]
        #[qproperty(
            QString,
            filter_lines,
            cxx_name = "filterLines",
            READ,
            NOTIFY = logs_changed
        )]
        // ── view state ──
        #[qproperty(QString, search_query, cxx_name = "searchQuery", READ, NOTIFY = logs_changed)]
        #[qproperty(bool, loading, READ, NOTIFY = logs_changed)]
        // ── error surface (stale flag drives the connect route) ──
        #[qproperty(QString, error, READ, NOTIFY = logs_changed)]
        #[qproperty(
            bool,
            error_auth_stale,
            cxx_name = "errorAuthStale",
            READ,
            NOTIFY = logs_changed
        )]
        // ── completed fetches (the smoke's refetch/poll proof) ──
        #[qproperty(i32, refresh_seq, cxx_name = "refreshSeq", READ, NOTIFY = logs_changed)]
        // ── auto-refresh (the page Timer binds running to it) ──
        #[qproperty(bool, auto_refresh, cxx_name = "autoRefresh", READ, NOTIFY = logs_changed)]
        #[qproperty(i32, poll_interval_ms, cxx_name = "pollIntervalMs", READ, NOTIFY = logs_changed)]
        // ── logssmoke mode (the offscreen driver attaches on it) ──
        #[qproperty(bool, logssmoke, READ, NOTIFY = logs_changed)]
        type Logs = super::LogsRust;

        /// Shared property-change notification for every property above.
        #[qsignal]
        #[cxx_name = "logsChanged"]
        fn logs_changed(self: Pin<&mut Self>);

        /// The logssmoke driver wrote its verdict; QML forwards this to
        /// `Qt.quit()` so main.rs can consume the `LOGSSMOKE_*` statics.
        #[qsignal]
        #[cxx_name = "logssmokeFinish"]
        fn logssmoke_finish(self: Pin<&mut Self>);

        /// Snapshot pump: drains engine snapshots onto the properties (the
        /// main.qml / smoke Timer calls it; all Qt mutations stay on the
        /// GUI thread).
        #[qinvokable]
        #[cxx_name = "pumpLogs"]
        fn pump_logs(self: Pin<&mut Self>);

        /// Attach to a saved connection profile (empty id = the selected
        /// profile; secrets never cross this boundary).
        #[qinvokable]
        #[cxx_name = "activate"]
        fn activate(self: Pin<&mut Self>, profile_id: &QString);

        /// Fresh tail (explicit retry / screen visit / poll tick).
        #[qinvokable]
        #[cxx_name = "refresh"]
        fn refresh(self: Pin<&mut Self>);

        /// One filter chip tap (mobile setFilters: store + reload).
        #[qinvokable]
        #[cxx_name = "setFilterFile"]
        fn set_filter_file(self: Pin<&mut Self>, value: &QString);

        /// One level chip tap.
        #[qinvokable]
        #[cxx_name = "setFilterLevel"]
        fn set_filter_level(self: Pin<&mut Self>, value: &QString);

        /// One component chip tap.
        #[qinvokable]
        #[cxx_name = "setFilterComponent"]
        fn set_filter_component(self: Pin<&mut Self>, value: &QString);

        /// One lines chip tap.
        #[qinvokable]
        #[cxx_name = "setFilterLines"]
        fn set_filter_lines(self: Pin<&mut Self>, value: i32);

        /// Set the client-side search filter (pure view change).
        #[qinvokable]
        #[cxx_name = "setSearch"]
        fn set_search(self: Pin<&mut Self>, query: &QString);

        /// Clear the search filter outright.
        #[qinvokable]
        #[cxx_name = "clearSearch"]
        fn clear_search(self: Pin<&mut Self>);

        /// Arm the auto-refresh poll (mobile startAutoRefresh parity).
        #[qinvokable]
        #[cxx_name = "startAutoRefresh"]
        fn start_auto_refresh(self: Pin<&mut Self>);

        /// Disarm the auto-refresh poll (mobile stopAutoRefresh parity).
        #[qinvokable]
        #[cxx_name = "stopAutoRefresh"]
        fn stop_auto_refresh(self: Pin<&mut Self>);

        /// --logssmoke only: canned fixture gateway, in-memory (no sockets,
        /// no stores).
        #[qinvokable]
        #[cxx_name = "startLogssmoke"]
        fn start_logssmoke(self: Pin<&mut Self>);

        /// Logssmoke driver's verdict (LogsSmoke.qml; never called in
        /// normal runs). First call wins — a late watchdog cannot overwrite.
        #[qinvokable]
        #[cxx_name = "finishLogssmoke"]
        fn finish_logssmoke(self: Pin<&mut Self>, failed: bool, report: &QString);
    }
}

/// Rust state behind the `Logs` QObject. Property fields ARE the storage.
pub struct LogsRust {
    row_lines: QStringList,
    filter_file: QString,
    filter_level: QString,
    filter_component: QString,
    filter_lines: QString,
    search_query: QString,
    loading: bool,
    error: QString,
    error_auth_stale: bool,
    refresh_seq: i32,
    auto_refresh: bool,
    poll_interval_ms: i32,
    logssmoke: bool,
    /// Owned logs engine (tokio sidecar + mpsc snapshot endpoint).
    engine: LogsEngine,
    /// Snapshot channel drained by `pump_logs` on the GUI thread.
    engine_rx: Arc<Mutex<std::sync::mpsc::Receiver<LogsSnapshot>>>,
}

impl Default for LogsRust {
    fn default() -> Self {
        LogsRust::with_engine_config(LogsEngineConfig::default())
    }
}

impl LogsRust {
    fn with_engine_config(cfg: LogsEngineConfig) -> Self {
        let engine = LogsEngine::with_config(cfg);
        let engine_rx = engine.receiver();
        Self {
            row_lines: QStringList::default(),
            filter_file: QString::default(),
            filter_level: QString::default(),
            filter_component: QString::default(),
            filter_lines: QString::default(),
            search_query: QString::default(),
            loading: false,
            error: QString::default(),
            error_auth_stale: false,
            refresh_seq: 0,
            // The PAGE arms the poll (mobile LifecycleStartEffect parity);
            // a QML Timer bound to this stays off until then.
            auto_refresh: false,
            // The engine's first snapshot carries the real value; this
            // boot value keeps the page Timer sane before it lands.
            poll_interval_ms: i32::try_from(POLL_INTERVAL_MS).unwrap_or(5_000),
            logssmoke: std::env::args().any(|arg| arg == "--logssmoke"),
            engine,
            engine_rx,
        }
    }
}

impl qobject::Logs {
    // ── invokables ───────────────────────────────────────────────────────

    /// Drain queued engine snapshots onto the properties (newest wins —
    /// cumulative states collapse at the frame level, chat pump parity).
    pub fn pump_logs(mut self: Pin<&mut Self>) {
        let newest = {
            let rx = self.as_ref().rust().engine_rx.clone();
            let guard = rx.lock().expect("logs engine receiver mutex poisoned");
            let mut last: Option<LogsSnapshot> = None;
            while let Ok(snapshot) = guard.try_recv() {
                last = Some(snapshot);
            }
            last
        };
        let Some(snapshot) = newest else {
            return;
        };
        self.as_mut().rust_set(|rust| {
            rust.row_lines = qsl_snap(snapshot.lines.iter().cloned());
            rust.filter_file = QString::from(snapshot.filters.file.as_str());
            rust.filter_level = QString::from(snapshot.filters.level.as_str());
            rust.filter_component = QString::from(snapshot.filters.component.as_str());
            rust.filter_lines = QString::from(snapshot.filters.lines.to_string().as_str());
            rust.search_query = QString::from(snapshot.search_query.as_str());
            rust.loading = snapshot.loading;
            rust.error = QString::from(snapshot.error.as_str());
            rust.error_auth_stale = snapshot.error_auth_stale;
            rust.refresh_seq = i32::try_from(snapshot.refresh_seq).unwrap_or(i32::MAX);
            rust.poll_interval_ms = i32::try_from(snapshot.poll_interval_ms).unwrap_or(5_000);
        });
        self.as_mut().logs_changed();
    }

    pub fn activate(mut self: Pin<&mut Self>, profile_id: &QString) {
        self.as_ref()
            .rust()
            .engine
            .activate(&profile_id.to_string());
        self.as_mut().logs_changed();
    }

    pub fn refresh(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.refresh();
        self.as_mut().logs_changed();
    }

    pub fn set_filter_file(mut self: Pin<&mut Self>, value: &QString) {
        self.as_ref().rust().engine.set_file(&value.to_string());
        self.as_mut().logs_changed();
    }

    pub fn set_filter_level(mut self: Pin<&mut Self>, value: &QString) {
        self.as_ref().rust().engine.set_level(&value.to_string());
        self.as_mut().logs_changed();
    }

    pub fn set_filter_component(mut self: Pin<&mut Self>, value: &QString) {
        self.as_ref()
            .rust()
            .engine
            .set_component(&value.to_string());
        self.as_mut().logs_changed();
    }

    pub fn set_filter_lines(mut self: Pin<&mut Self>, value: i32) {
        self.as_ref().rust().engine.set_lines(i64::from(value));
        self.as_mut().logs_changed();
    }

    pub fn set_search(mut self: Pin<&mut Self>, query: &QString) {
        self.as_ref().rust().engine.set_search(&query.to_string());
        self.as_mut().logs_changed();
    }

    pub fn clear_search(mut self: Pin<&mut Self>) {
        self.as_mut().rust_set(|rust| rust.engine.set_search(""));
        self.as_mut().logs_changed();
    }

    pub fn start_auto_refresh(mut self: Pin<&mut Self>) {
        // Guard (mobile startAutoRefresh: re-arming an active job is a
        // no-op).
        if !self.as_ref().rust().auto_refresh {
            self.as_mut().rust_set(|rust| rust.auto_refresh = true);
        }
        self.as_mut().logs_changed();
    }

    pub fn stop_auto_refresh(mut self: Pin<&mut Self>) {
        if self.as_ref().rust().auto_refresh {
            self.as_mut().rust_set(|rust| rust.auto_refresh = false);
        }
        self.as_mut().logs_changed();
    }

    pub fn start_logssmoke(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.start_fixture();
        self.as_mut().logs_changed();
    }

    pub fn finish_logssmoke(mut self: Pin<&mut Self>, failed: bool, report: &QString) {
        // First verdict wins (selftest/sessionsmoke precedent).
        if LOGSSMOKE_DONE.swap(true, Ordering::SeqCst) {
            return;
        }
        *LOGSSMOKE_REPORT.lock().expect("logssmoke report poisoned") = report.to_string();
        LOGSSMOKE_FAILED.store(failed, Ordering::SeqCst);
        self.as_mut().logssmoke_finish();
    }

    // ── helper (GUI thread only) ─────────────────────────────────────────

    /// Mutate the Rust state through the pinned wrapper in one borrow.
    fn rust_set(mut self: Pin<&mut Self>, f: impl FnOnce(&mut LogsRust)) {
        // See chat_bridge.rs: LogsRust is a plain data struct (Unpin); the
        // pinned cxx-qt wrapper yields &mut for the closure.
        f(self.as_mut().rust_mut().get_mut());
    }
}

fn qsl_snap(items: impl IntoIterator<Item = String>) -> QStringList {
    items.into_iter().map(QString::from).collect()
}
