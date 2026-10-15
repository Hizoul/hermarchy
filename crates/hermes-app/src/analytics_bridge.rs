//! E4.3 Analytics bridge — the QObject wiring the analytics engine into QML.
//!
//! Split mirrors the logs/cron bridges: ALL logic lives in the Qt-free engine
//! ([`crate::analytics`]) and its pure view builder ([`crate::analytics::view_of`]).
//! This file only binds engine snapshots to Qt properties and forwards
//! GUI-side commands. The screen renders one typed `viewJson` property (the
//! serialised [`crate::analytics::AnalyticsView`]) plus the typed scalars
//! `days`, `loading` and `dayOptions`; the cxx-qt 0.10 bridge has no list-model
//! surface, so the daily rows travel inside the JSON.
//!
//! Window selection: the QML chips and the Alt+1/2/3 registry actions both
//! end in `selectWindow`. The engine owns no timers; the page's refresh rides
//! the shell's pump Timer (main.qml).
//!
//! Smoke discipline: `startAnalyticssmoke` applies the canned fixture
//! in-memory. While the fixture is armed, activate/selectWindow/refresh are
//! no-ops, so the smoke never opens a profile store or a socket.

use core::pin::Pin;
use cxx_qt::CxxQtType;
use cxx_qt_lib::{QString, QStringList};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::analytics::{
    AnalyticsEngine, AnalyticsEngineConfig, AnalyticsOp, AnalyticsSnapshot, DAY_OPTIONS,
    DEFAULT_DAYS, Section, fixture_snapshot, view_of,
};
use crate::analytics_models::{Column, ModelSort, fixture_models, table_json};

/// The bridge's whole rendered view: the engine's `AnalyticsView` with the
/// E4.4 per-model table merged under `models`. The table depends on the sort,
/// so a sort change re-renders from the last snapshot without new data.
fn render_json(snapshot: &AnalyticsSnapshot, sort: ModelSort) -> String {
    let mut value = serde_json::to_value(view_of(snapshot)).unwrap_or(serde_json::Value::Null);
    if let serde_json::Value::Object(map) = &mut value {
        map.insert("models".to_owned(), table_json(snapshot, sort));
    }
    value.to_string()
}

/// Analyticssmoke verdict statics — consumed by main.rs after the event loop
/// exits (LOGSSMOKE_* pattern). No secrets ever ride here.
pub static ANALYTICSSMOKE_DONE: AtomicBool = AtomicBool::new(false);
pub static ANALYTICSSMOKE_FAILED: AtomicBool = AtomicBool::new(false);
pub static ANALYTICSSMOKE_REPORT: Mutex<String> = Mutex::new(String::new());

/// The bridge definition for the analytics QObject.
#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        /// A Qt Core UTF-16 string.
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qstringlist.h");
        /// The day-window chip labels (`"7"`, `"30"`, `"90"`).
        type QStringList = cxx_qt_lib::QStringList;
    }

    extern "RustQt" {
        /// Analytics screen state + the engine handle (card E4.3).
        #[qobject]
        #[qml_element]
        // ── the selected trailing window (days) ──
        #[qproperty(i32, days, READ, NOTIFY = analytics_changed)]
        #[qproperty(QStringList, day_options, cxx_name = "dayOptions", READ, NOTIFY = analytics_changed)]
        // ── the usage section is fetching (stale data may still show) ──
        #[qproperty(bool, loading, READ, NOTIFY = analytics_changed)]
        // ── the whole rendered view (serialised AnalyticsView) ──
        #[qproperty(QString, view_json, cxx_name = "viewJson", READ, NOTIFY = analytics_changed)]
        // ── analyticssmoke mode (the offscreen driver attaches on it) ──
        #[qproperty(bool, analyticssmoke, READ, NOTIFY = analytics_changed)]
        type Analytics = super::AnalyticsRust;

        /// Shared property-change notification for every property above.
        #[qsignal]
        #[cxx_name = "analyticsChanged"]
        fn analytics_changed(self: Pin<&mut Self>);

        /// The analyticssmoke driver wrote its verdict; QML forwards this to
        /// `Qt.quit()` so main.rs can consume the `ANALYTICSSMOKE_*` statics.
        #[qsignal]
        #[cxx_name = "analyticssmokeFinish"]
        fn analyticssmoke_finish(self: Pin<&mut Self>);

        /// Snapshot pump: drains engine snapshots onto the properties (main.qml
        /// Timer; all Qt mutations stay on the GUI thread).
        #[qinvokable]
        #[cxx_name = "pumpAnalytics"]
        fn pump_analytics(self: Pin<&mut Self>);

        /// Attach to a saved connection profile (empty id = the selected
        /// profile; secrets never cross this boundary).
        #[qinvokable]
        #[cxx_name = "activate"]
        fn activate(self: Pin<&mut Self>, profile_id: &QString);

        /// Select a trailing window (7 / 30 / 90) and revalidate it. Any other
        /// value is ignored.
        #[qinvokable]
        #[cxx_name = "selectWindow"]
        fn select_window(self: Pin<&mut Self>, days: i32);

        /// Revalidate the selected window (screen visit / explicit retry).
        #[qinvokable]
        #[cxx_name = "refresh"]
        fn refresh(self: Pin<&mut Self>);

        /// E4.4: sort the per-model table by a column index (the header
        /// click / Enter). The active column flips; another column takes its
        /// default direction. An out-of-range index is ignored.
        #[qinvokable]
        #[cxx_name = "sortModelsBy"]
        fn sort_models_by(self: Pin<&mut Self>, column: i32);

        /// E4.4: the next column with its default direction (Alt+S).
        #[qinvokable]
        #[cxx_name = "cycleModelSort"]
        fn cycle_model_sort(self: Pin<&mut Self>);

        /// E4.4: reverse the per-model table's direction (Alt+D).
        #[qinvokable]
        #[cxx_name = "flipModelSortDirection"]
        fn flip_model_sort_direction(self: Pin<&mut Self>);

        /// --analyticssmoke only: canned fixture applied in memory (no sockets,
        /// no stores). Arms the no-op guard for the engine ops.
        #[qinvokable]
        #[cxx_name = "startAnalyticssmoke"]
        fn start_analyticssmoke(self: Pin<&mut Self>);

        /// Analyticssmoke driver's verdict (AnalyticsSmoke.qml; never called in
        /// normal runs). First call wins — a late watchdog cannot overwrite.
        #[qinvokable]
        #[cxx_name = "finishAnalyticssmoke"]
        fn finish_analyticssmoke(self: Pin<&mut Self>, failed: bool, report: &QString);
    }
}

/// Rust state behind the `Analytics` QObject. Property fields ARE the storage.
pub struct AnalyticsRust {
    days: i32,
    day_options: QStringList,
    loading: bool,
    view_json: QString,
    analyticssmoke: bool,
    /// The fixture guard: set by `startAnalyticssmoke`, never cleared.
    fixture: bool,
    /// Owned analytics engine (tokio sidecar + mpsc snapshot endpoint).
    engine: AnalyticsEngine,
    /// Snapshot channel drained by `pump_analytics` on the GUI thread.
    engine_rx: Arc<Mutex<std::sync::mpsc::Receiver<AnalyticsSnapshot>>>,
    /// The last snapshot applied: a sort change re-renders from it.
    snapshot: AnalyticsSnapshot,
    /// The per-model table's sort (E4.4). Lives here, not in QML.
    model_sort: ModelSort,
}

impl Default for AnalyticsRust {
    fn default() -> Self {
        let engine = AnalyticsEngine::with_config(AnalyticsEngineConfig::default());
        let engine_rx = engine.receiver();
        // The boot view is the empty one (every figure "—"), so the first
        // paint never shows a fabricated zero.
        let snapshot = AnalyticsSnapshot::default();
        let model_sort = ModelSort::default();
        let boot = render_json(&snapshot, model_sort);
        Self {
            days: i32::try_from(DEFAULT_DAYS).unwrap_or(30),
            day_options: DAY_OPTIONS
                .iter()
                .map(|d| QString::from(d.to_string().as_str()))
                .collect(),
            loading: false,
            view_json: QString::from(boot.as_str()),
            analyticssmoke: std::env::args().any(|arg| arg == "--analyticssmoke"),
            fixture: false,
            engine,
            engine_rx,
            snapshot,
            model_sort,
        }
    }
}

impl qobject::Analytics {
    // ── invokables ───────────────────────────────────────────────────────

    /// Drain queued engine snapshots onto the properties (newest wins).
    pub fn pump_analytics(mut self: Pin<&mut Self>) {
        let newest = {
            let rx = self.as_ref().rust().engine_rx.clone();
            let guard = rx.lock().expect("analytics engine receiver mutex poisoned");
            let mut last: Option<AnalyticsSnapshot> = None;
            while let Ok(snapshot) = guard.try_recv() {
                last = Some(snapshot);
            }
            last
        };
        let Some(snapshot) = newest else {
            return;
        };
        self.as_mut().apply_snapshot(&snapshot);
    }

    pub fn activate(self: Pin<&mut Self>, profile_id: &QString) {
        if self.as_ref().rust().fixture {
            return;
        }
        self.as_ref().rust().engine.send(AnalyticsOp::Activate {
            profile_id: profile_id.to_string(),
        });
    }

    pub fn select_window(self: Pin<&mut Self>, days: i32) {
        if self.as_ref().rust().fixture || !DAY_OPTIONS.contains(&i64::from(days)) {
            return;
        }
        self.as_ref().rust().engine.send(AnalyticsOp::SelectWindow {
            days: i64::from(days),
        });
    }

    pub fn refresh(self: Pin<&mut Self>) {
        if self.as_ref().rust().fixture {
            return;
        }
        self.as_ref().rust().engine.send(AnalyticsOp::Refresh);
    }

    pub fn start_analyticssmoke(mut self: Pin<&mut Self>) {
        self.as_mut().rust_set(|rust| rust.fixture = true);
        let mut snapshot = fixture_snapshot(DEFAULT_DAYS);
        // E4.4: the canned `/models` section, so the table path runs too.
        snapshot.entry.models = Section::Ready(fixture_models());
        self.as_mut().apply_snapshot(&snapshot);
    }

    /// E4.4: header click / Enter. Out-of-range indices are ignored.
    pub fn sort_models_by(mut self: Pin<&mut Self>, column: i32) {
        let Some(column) = Column::from_index(column) else {
            return;
        };
        let next = self.as_ref().rust().model_sort.choose(column);
        self.as_mut().set_model_sort(next);
    }

    /// E4.4: keyboard next column (Alt+S).
    pub fn cycle_model_sort(mut self: Pin<&mut Self>) {
        let next = self.as_ref().rust().model_sort.cycle_next();
        self.as_mut().set_model_sort(next);
    }

    /// E4.4: keyboard direction flip (Alt+D).
    pub fn flip_model_sort_direction(mut self: Pin<&mut Self>) {
        let next = self.as_ref().rust().model_sort.flip();
        self.as_mut().set_model_sort(next);
    }

    pub fn finish_analyticssmoke(mut self: Pin<&mut Self>, failed: bool, report: &QString) {
        // First verdict wins (selftest/logssmoke precedent).
        if ANALYTICSSMOKE_DONE.swap(true, Ordering::SeqCst) {
            return;
        }
        *ANALYTICSSMOKE_REPORT
            .lock()
            .expect("analyticssmoke report poisoned") = report.to_string();
        ANALYTICSSMOKE_FAILED.store(failed, Ordering::SeqCst);
        self.as_mut().analyticssmoke_finish();
    }

    // ── helpers (GUI thread only) ────────────────────────────────────────

    /// Project one engine snapshot onto the Qt properties.
    fn apply_snapshot(mut self: Pin<&mut Self>, snapshot: &AnalyticsSnapshot) {
        let view = view_of(snapshot);
        let json = render_json(snapshot, self.as_ref().rust().model_sort);
        let stored = snapshot.clone();
        self.as_mut().rust_set(|rust| {
            rust.days = i32::try_from(snapshot.days).unwrap_or(DEFAULT_DAYS as i32);
            rust.loading = view.loading;
            rust.view_json = QString::from(json.as_str());
            rust.snapshot = stored;
        });
        self.as_mut().analytics_changed();
    }

    /// Store a new sort and re-render the table from the last snapshot. The
    /// window fields are not touched, so a sort before any data is harmless.
    fn set_model_sort(mut self: Pin<&mut Self>, sort: ModelSort) {
        let json = render_json(&self.as_ref().rust().snapshot, sort);
        self.as_mut().rust_set(|rust| {
            rust.model_sort = sort;
            rust.view_json = QString::from(json.as_str());
        });
        self.as_mut().analytics_changed();
    }

    /// Mutate the Rust state through the pinned wrapper in one borrow.
    fn rust_set(mut self: Pin<&mut Self>, f: impl FnOnce(&mut AnalyticsRust)) {
        // See logs_bridge.rs: AnalyticsRust is a plain data struct (Unpin).
        f(self.as_mut().rust_mut().get_mut());
    }
}
