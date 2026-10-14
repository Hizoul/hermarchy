//! E2.2 Cron bridge — the QObject wiring the cron engine into QML.
//!
//! Split mirrors T8/E1.2/E1.4: ALL logic lives in the Qt-free engine
//! ([`crate::cron`]); this file only binds engine snapshots to Qt
//! properties and forwards GUI-side commands. The list renders from the
//! card-locked PARALLEL QStringList properties (per-row companions
//! consumed by a Repeater) — cxx-qt 0.10 has NO list-model surface
//! (protocol-notes bridge decision).
//!
//! Secrets discipline: nothing here logs; ids travel engine-ward only.
//! Every QML-facing invokable carries an explicit `cxx_name` (cxx-qt 0.10
//! does NOT auto-camelCase — traced, repo rule).

use core::pin::Pin;
use cxx_qt::CxxQtType;
use cxx_qt_lib::{QString, QStringList};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::cron::{CronEngine, CronEngineConfig, CronSnapshot};

/// Cronsmoke verdict statics — consumed by main.rs after the event loop
/// exits (LOGSSMOKE_* pattern). No secrets ever ride here.
pub static CRONSMOKE_DONE: AtomicBool = AtomicBool::new(false);
pub static CRONSMOKE_FAILED: AtomicBool = AtomicBool::new(false);
pub static CRONSMOKE_REPORT: Mutex<String> = Mutex::new(String::new());

/// The bridge definition for the cron QObject.
#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        /// A Qt Core UTF-16 string.
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qstringlist.h");
        /// A Qt Core list of strings (cron rows into QML).
        type QStringList = cxx_qt_lib::QStringList;
    }

    extern "RustQt" {
        /// Cron screen state + the engine handle (card E2.2).
        #[qobject]
        #[qml_element]
        // ── the row view: parallel arrays (Repeater model) ──
        #[qproperty(QStringList, row_ids, cxx_name = "rowIds", READ, NOTIFY = cron_changed)]
        #[qproperty(
            QStringList,
            row_names,
            cxx_name = "rowNames",
            READ,
            NOTIFY = cron_changed
        )]
        #[qproperty(
            QStringList,
            row_badges,
            cxx_name = "rowBadges",
            READ,
            NOTIFY = cron_changed
        )]
        #[qproperty(
            QStringList,
            row_slots,
            cxx_name = "rowSlots",
            READ,
            NOTIFY = cron_changed
        )]
        #[qproperty(
            QStringList,
            row_schedule_human,
            cxx_name = "rowScheduleHuman",
            READ,
            NOTIFY = cron_changed
        )]
        #[qproperty(
            QStringList,
            row_schedule_raw,
            cxx_name = "rowScheduleRaw",
            READ,
            NOTIFY = cron_changed
        )]
        #[qproperty(
            QStringList,
            row_runs,
            cxx_name = "rowRuns",
            READ,
            NOTIFY = cron_changed
        )]
        #[qproperty(
            QStringList,
            row_nexts,
            cxx_name = "rowNexts",
            READ,
            NOTIFY = cron_changed
        )]
        #[qproperty(
            QStringList,
            row_fires,
            cxx_name = "rowFires",
            READ,
            NOTIFY = cron_changed
        )]
        #[qproperty(
            QStringList,
            row_can_pause,
            cxx_name = "rowCanPause",
            READ,
            NOTIFY = cron_changed
        )]
        #[qproperty(
            QStringList,
            row_can_resume,
            cxx_name = "rowCanResume",
            READ,
            NOTIFY = cron_changed
        )]
        // ── view state ──
        #[qproperty(bool, loading, READ, NOTIFY = cron_changed)]
        // ── error surfaces (the stale flag drives the connect route) ──
        #[qproperty(QString, error, READ, NOTIFY = cron_changed)]
        #[qproperty(
            bool,
            error_auth_stale,
            cxx_name = "errorAuthStale",
            READ,
            NOTIFY = cron_changed
        )]
        #[qproperty(QString, action_error, cxx_name = "actionError", READ, NOTIFY = cron_changed)]
        // ── the armed delete target ("" = none; the QML dialog is dumb) ──
        #[qproperty(
            QString,
            delete_target_id,
            cxx_name = "deleteTargetId",
            READ,
            NOTIFY = cron_changed
        )]
        #[qproperty(
            QString,
            delete_target_name,
            cxx_name = "deleteTargetName",
            READ,
            NOTIFY = cron_changed
        )]
        // ── completed list deliveries (the smoke's relist assertion) ──
        #[qproperty(i32, refresh_seq, cxx_name = "refreshSeq", READ, NOTIFY = cron_changed)]
        // ── cronsmoke mode (the offscreen driver attaches on it) ──
        #[qproperty(bool, cronsmoke, READ, NOTIFY = cron_changed)]
        type Cron = super::CronRust;

        /// Shared property-change notification for every property above.
        #[qsignal]
        #[cxx_name = "cronChanged"]
        fn cron_changed(self: Pin<&mut Self>);

        /// The cronsmoke driver wrote its verdict; QML forwards this to
        /// `Qt.quit()` so main.rs can consume the `CRONSMOKE_*` statics.
        #[qsignal]
        #[cxx_name = "cronsmokeFinish"]
        fn cronsmoke_finish(self: Pin<&mut Self>);

        /// Snapshot pump: drains engine snapshots onto the properties (the
        /// main.qml / smoke Timer calls it; all Qt mutations stay on the
        /// GUI thread).
        #[qinvokable]
        #[cxx_name = "pumpCron"]
        fn pump_cron(self: Pin<&mut Self>);

        /// Attach to a saved connection profile (empty id = the selected
        /// profile; secrets never cross this boundary).
        #[qinvokable]
        #[cxx_name = "activate"]
        fn activate(self: Pin<&mut Self>, profile_id: &QString);

        /// Fresh list (explicit retry / screen visit / manual refresh).
        #[qinvokable]
        #[cxx_name = "refresh"]
        fn refresh(self: Pin<&mut Self>);

        /// Pause a job (mobile POST pause — the display state re-lists).
        #[qinvokable]
        #[cxx_name = "pause"]
        fn pause(self: Pin<&mut Self>, id: &QString);

        /// Resume a job (mobile POST resume).
        #[qinvokable]
        #[cxx_name = "resume"]
        fn resume(self: Pin<&mut Self>, id: &QString);

        /// Trigger a fire-now (mobile POST trigger).
        #[qinvokable]
        #[cxx_name = "trigger"]
        fn trigger(self: Pin<&mut Self>, id: &QString);

        /// Arm the delete-confirm target (the QML dialog opens; NOTHING
        /// deletes until `confirmDelete`).
        #[qinvokable]
        #[cxx_name = "requestDelete"]
        fn request_delete(self: Pin<&mut Self>, id: &QString);

        /// Disarm the delete target (the dialog's Cancel).
        #[qinvokable]
        #[cxx_name = "cancelDelete"]
        fn cancel_delete(self: Pin<&mut Self>);

        /// Run the armed delete and disarm (the dialog's Delete button).
        #[qinvokable]
        #[cxx_name = "confirmDelete"]
        fn confirm_delete(self: Pin<&mut Self>);

        /// --cronsmoke only: canned fixture gateway, in-memory (no sockets,
        /// no stores).
        #[qinvokable]
        #[cxx_name = "startCronsmoke"]
        fn start_cronsmoke(self: Pin<&mut Self>);

        /// Fixture-only stand-in for the global `cron.changed` broadcast
        /// (the smoke drives the silent-relist leg deterministically); a
        /// no-op in real mode.
        #[qinvokable]
        #[cxx_name = "debugPushChanged"]
        fn debug_push_changed(self: Pin<&mut Self>);

        /// Cronsmoke driver's verdict (CronSmoke.qml; never called in
        /// normal runs). First call wins — a late watchdog cannot overwrite.
        #[qinvokable]
        #[cxx_name = "finishCronsmoke"]
        fn finish_cronsmoke(self: Pin<&mut Self>, failed: bool, report: &QString);
    }
}

/// Rust state behind the `Cron` QObject. Property fields ARE the storage.
pub struct CronRust {
    row_ids: QStringList,
    row_names: QStringList,
    row_badges: QStringList,
    row_slots: QStringList,
    row_schedule_human: QStringList,
    row_schedule_raw: QStringList,
    row_runs: QStringList,
    row_nexts: QStringList,
    row_fires: QStringList,
    row_can_pause: QStringList,
    row_can_resume: QStringList,
    loading: bool,
    error: QString,
    error_auth_stale: bool,
    action_error: QString,
    delete_target_id: QString,
    delete_target_name: QString,
    refresh_seq: i32,
    cronsmoke: bool,
    /// Owned cron engine (tokio sidecar + mpsc snapshot endpoint).
    engine: CronEngine,
    /// Snapshot channel drained by `pump_cron` on the GUI thread.
    engine_rx: Arc<Mutex<std::sync::mpsc::Receiver<CronSnapshot>>>,
}

impl Default for CronRust {
    fn default() -> Self {
        CronRust::with_engine_config(CronEngineConfig::default())
    }
}

impl CronRust {
    fn with_engine_config(cfg: CronEngineConfig) -> Self {
        let engine = CronEngine::with_config(cfg);
        let engine_rx = engine.receiver();
        Self {
            row_ids: QStringList::default(),
            row_names: QStringList::default(),
            row_badges: QStringList::default(),
            row_slots: QStringList::default(),
            row_schedule_human: QStringList::default(),
            row_schedule_raw: QStringList::default(),
            row_runs: QStringList::default(),
            row_nexts: QStringList::default(),
            row_fires: QStringList::default(),
            row_can_pause: QStringList::default(),
            row_can_resume: QStringList::default(),
            loading: false,
            error: QString::default(),
            error_auth_stale: false,
            action_error: QString::default(),
            delete_target_id: QString::default(),
            delete_target_name: QString::default(),
            refresh_seq: 0,
            cronsmoke: std::env::args().any(|arg| arg == "--cronsmoke"),
            engine,
            engine_rx,
        }
    }
}

impl qobject::Cron {
    // ── invokables ───────────────────────────────────────────────────────

    /// Drain queued engine snapshots onto the properties (newest wins —
    /// cumulative states collapse at the frame level, pump parity).
    pub fn pump_cron(mut self: Pin<&mut Self>) {
        let newest = {
            let rx = self.as_ref().rust().engine_rx.clone();
            let guard = rx.lock().expect("cron engine receiver mutex poisoned");
            let mut last: Option<CronSnapshot> = None;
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
            rust.row_names = qsl_snap(snapshot.rows.iter().map(|r| r.name.clone()));
            rust.row_badges = qsl_snap(snapshot.rows.iter().map(|r| r.badge.to_owned()));
            rust.row_slots = qsl_snap(snapshot.rows.iter().map(|r| r.slot.to_owned()));
            rust.row_schedule_human =
                qsl_snap(snapshot.rows.iter().map(|r| r.schedule_human.clone()));
            rust.row_schedule_raw = qsl_snap(snapshot.rows.iter().map(|r| r.schedule_raw.clone()));
            rust.row_runs = qsl_snap(snapshot.rows.iter().map(|r| r.run.clone()));
            rust.row_nexts = qsl_snap(snapshot.rows.iter().map(|r| r.next.clone()));
            rust.row_fires = qsl_snap(snapshot.rows.iter().map(|r| r.fire.clone()));
            rust.row_can_pause = qsl_snap(snapshot.rows.iter().map(|r| r.can_pause.to_string()));
            rust.row_can_resume = qsl_snap(snapshot.rows.iter().map(|r| r.can_resume.to_string()));
            rust.loading = snapshot.loading;
            rust.error = QString::from(snapshot.error.as_str());
            rust.error_auth_stale = snapshot.error_auth_stale;
            rust.action_error = QString::from(snapshot.action_error.as_str());
            rust.delete_target_id = QString::from(snapshot.delete_target_id.as_str());
            rust.delete_target_name = QString::from(snapshot.delete_target_name.as_str());
            rust.refresh_seq = i32::try_from(snapshot.refresh_seq).unwrap_or(i32::MAX);
        });
        self.as_mut().cron_changed();
    }

    pub fn activate(mut self: Pin<&mut Self>, profile_id: &QString) {
        self.as_ref()
            .rust()
            .engine
            .activate(&profile_id.to_string());
        self.as_mut().cron_changed();
    }

    pub fn refresh(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.refresh();
        self.as_mut().cron_changed();
    }

    pub fn pause(mut self: Pin<&mut Self>, id: &QString) {
        self.as_ref().rust().engine.pause(&id.to_string());
        self.as_mut().cron_changed();
    }

    pub fn resume(mut self: Pin<&mut Self>, id: &QString) {
        self.as_ref().rust().engine.resume(&id.to_string());
        self.as_mut().cron_changed();
    }

    pub fn trigger(mut self: Pin<&mut Self>, id: &QString) {
        self.as_ref().rust().engine.trigger(&id.to_string());
        self.as_mut().cron_changed();
    }

    pub fn request_delete(mut self: Pin<&mut Self>, id: &QString) {
        self.as_ref().rust().engine.request_delete(&id.to_string());
        self.as_mut().cron_changed();
    }

    pub fn cancel_delete(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.cancel_delete();
        self.as_mut().cron_changed();
    }

    pub fn confirm_delete(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.confirm_delete();
        self.as_mut().cron_changed();
    }

    pub fn start_cronsmoke(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.start_fixture();
        self.as_mut().cron_changed();
    }

    pub fn debug_push_changed(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.debug_push_changed();
        self.as_mut().cron_changed();
    }

    pub fn finish_cronsmoke(mut self: Pin<&mut Self>, failed: bool, report: &QString) {
        // First verdict wins (selftest/smoke precedent).
        if CRONSMOKE_DONE.swap(true, Ordering::SeqCst) {
            return;
        }
        *CRONSMOKE_REPORT.lock().expect("cronsmoke report poisoned") = report.to_string();
        CRONSMOKE_FAILED.store(failed, Ordering::SeqCst);
        self.as_mut().cronsmoke_finish();
    }

    // ── helper (GUI thread only) ─────────────────────────────────────────

    /// Mutate the Rust state through the pinned wrapper in one borrow.
    fn rust_set(mut self: Pin<&mut Self>, f: impl FnOnce(&mut CronRust)) {
        // See chat_bridge.rs: CronRust is a plain data struct (Unpin); the
        // pinned cxx-qt wrapper yields &mut for the closure.
        f(self.as_mut().rust_mut().get_mut());
    }
}

fn qsl_snap(items: impl IntoIterator<Item = String>) -> QStringList {
    items.into_iter().map(QString::from).collect()
}
