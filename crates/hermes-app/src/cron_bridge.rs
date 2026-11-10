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
            row_can_cancel,
            cxx_name = "rowCanCancel",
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
        #[qproperty(QString, action_notice, cxx_name = "actionNotice", READ, NOTIFY = cron_changed)]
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
        // ── the editor (E2.3; every field resets on close via the pump) ──
        #[qproperty(bool, editor_open, cxx_name = "editorOpen", READ, NOTIFY = cron_changed)]
        #[qproperty(bool, editor_is_new, cxx_name = "editorIsNew", READ, NOTIFY = cron_changed)]
        #[qproperty(QString, editor_job_id, cxx_name = "editorJobId", READ, NOTIFY = cron_changed)]
        #[qproperty(bool, editor_loading, cxx_name = "editorLoading", READ, NOTIFY = cron_changed)]
        #[qproperty(bool, editor_saving, cxx_name = "editorSaving", READ, NOTIFY = cron_changed)]
        // mobile hasChanges — the discard-confirm gate lives QML-side
        // against this engine truth.
        #[qproperty(bool, editor_dirty, cxx_name = "editorDirty", READ, NOTIFY = cron_changed)]
        #[qproperty(QString, editor_name, cxx_name = "editorName", READ, NOTIFY = cron_changed)]
        #[qproperty(QString, editor_schedule, cxx_name = "editorSchedule", READ, NOTIFY = cron_changed)]
        #[qproperty(QString, editor_prompt, cxx_name = "editorPrompt", READ, NOTIFY = cron_changed)]
        #[qproperty(QString, editor_deliver, cxx_name = "editorDeliver", READ, NOTIFY = cron_changed)]
        #[qproperty(QString, editor_skills, cxx_name = "editorSkills", READ, NOTIFY = cron_changed)]
        #[qproperty(QString, editor_model, cxx_name = "editorModel", READ, NOTIFY = cron_changed)]
        #[qproperty(QString, editor_provider, cxx_name = "editorProvider", READ, NOTIFY = cron_changed)]
        #[qproperty(QString, editor_base_url, cxx_name = "editorBaseUrl", READ, NOTIFY = cron_changed)]
        #[qproperty(QString, editor_script, cxx_name = "editorScript", READ, NOTIFY = cron_changed)]
        #[qproperty(QString, editor_workdir, cxx_name = "editorWorkdir", READ, NOTIFY = cron_changed)]
        #[qproperty(QString, editor_timezone, cxx_name = "editorTimezone", READ, NOTIFY = cron_changed)]
        #[qproperty(QString, editor_grace_minutes, cxx_name = "editorGraceMinutes", READ, NOTIFY = cron_changed)]
        #[qproperty(QString, editor_catch_up, cxx_name = "editorCatchUp", READ, NOTIFY = cron_changed)]
        #[qproperty(bool, editor_no_agent, cxx_name = "editorNoAgent", READ, NOTIFY = cron_changed)]
        #[qproperty(bool, editor_run_continuity, cxx_name = "editorRunContinuity", READ, NOTIFY = cron_changed)]
        #[qproperty(QString, editor_monitor_mode, cxx_name = "editorMonitorMode", READ, NOTIFY = cron_changed)]
        #[qproperty(QString, editor_monitor_script, cxx_name = "editorMonitorScript", READ, NOTIFY = cron_changed)]
        #[qproperty(QString, editor_monitor_url, cxx_name = "editorMonitorUrl", READ, NOTIFY = cron_changed)]
        // validation (inline per field) + load/save failure surfaces
        #[qproperty(QString, editor_schedule_error, cxx_name = "editorScheduleError", READ, NOTIFY = cron_changed)]
        #[qproperty(QString, editor_error, cxx_name = "editorError", READ, NOTIFY = cron_changed)]
        // the blueprint catalog + selected ("" = the blank job)
        #[qproperty(QStringList, editor_blueprint_keys, cxx_name = "editorBlueprintKeys", READ, NOTIFY = cron_changed)]
        #[qproperty(QStringList, editor_blueprint_titles, cxx_name = "editorBlueprintTitles", READ, NOTIFY = cron_changed)]
        #[qproperty(QString, editor_blueprint_description, cxx_name = "editorBlueprintDescription", READ, NOTIFY = cron_changed)]
        #[qproperty(QString, editor_selected_blueprint_key, cxx_name = "editorSelectedBlueprintKey", READ, NOTIFY = cron_changed)]
        // the SELECTED blueprint's slot fields (parallel arrays; "" = blank mode)
        #[qproperty(QStringList, editor_slot_names, cxx_name = "editorSlotNames", READ, NOTIFY = cron_changed)]
        #[qproperty(QStringList, editor_slot_labels, cxx_name = "editorSlotLabels", READ, NOTIFY = cron_changed)]
        #[qproperty(QStringList, editor_slot_types, cxx_name = "editorSlotTypes", READ, NOTIFY = cron_changed)]
        #[qproperty(QStringList, editor_slot_options, cxx_name = "editorSlotOptions", READ, NOTIFY = cron_changed)]
        #[qproperty(QStringList, editor_slot_helps, cxx_name = "editorSlotHelps", READ, NOTIFY = cron_changed)]
        #[qproperty(QStringList, editor_slot_values, cxx_name = "editorSlotValues", READ, NOTIFY = cron_changed)]
        // the delivery picker feed + display names (parallel)
        #[qproperty(QStringList, editor_delivery_options, cxx_name = "editorDeliveryOptions", READ, NOTIFY = cron_changed)]
        #[qproperty(QStringList, editor_delivery_names, cxx_name = "editorDeliveryNames", READ, NOTIFY = cron_changed)]
        // --cronsmoke only: the last save-shaped wire body (exact-body
        // fixture asserts; empty in real mode)
        #[qproperty(QString, debug_save_wire, cxx_name = "debugSaveWire", READ, NOTIFY = cron_changed)]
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

        /// Stop the in-flight run of a job (mobile POST cancel).
        #[qinvokable]
        #[cxx_name = "cancel"]
        fn cancel(self: Pin<&mut Self>, id: &QString);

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

        // ── the editor (E2.3) ──
        /// Open the NEW-job editor (fresh state + blueprints + targets).
        #[qinvokable]
        #[cxx_name = "openEditorNew"]
        fn open_editor_new(self: Pin<&mut Self>);

        /// Open the editor on a job (prefill from GET api/cron/jobs/{id}).
        #[qinvokable]
        #[cxx_name = "openEditor"]
        fn open_editor(self: Pin<&mut Self>, id: &QString);

        /// Close the editor (mobile closeEditor — full reset; the discard
        /// confirm gates the CALLER, not the engine).
        #[qinvokable]
        #[cxx_name = "closeEditor"]
        fn close_editor(self: Pin<&mut Self>);

        /// Pick a start-from blueprint ("" = the blank job).
        #[qinvokable]
        #[cxx_name = "selectBlueprint"]
        fn select_blueprint(self: Pin<&mut Self>, key: &QString);

        /// Edit one blueprint slot value.
        #[qinvokable]
        #[cxx_name = "setBlueprintValue"]
        fn set_blueprint_value(self: Pin<&mut Self>, name: &QString, value: &QString);

        /// Set one named field (mobile updateEditorField incl. the
        /// monitor exclusivity rule).
        #[qinvokable]
        #[cxx_name = "setEditorField"]
        fn set_editor_field(self: Pin<&mut Self>, name: &QString, value: &QString);

        /// Switch the monitor mode (off/script/url).
        #[qinvokable]
        #[cxx_name = "setMonitorMode"]
        fn set_monitor_mode(self: Pin<&mut Self>, mode: &QString);

        /// Flip no-agent (clears the monitor section when turning on).
        #[qinvokable]
        #[cxx_name = "toggleNoAgent"]
        fn toggle_no_agent(self: Pin<&mut Self>);

        /// Flip run continuity (context_from ["self"]).
        #[qinvokable]
        #[cxx_name = "toggleRunContinuity"]
        fn toggle_run_continuity(self: Pin<&mut Self>);

        /// Validate + dispatch the save (instantiate / create / PUT).
        #[qinvokable]
        #[cxx_name = "saveEditor"]
        fn save_editor(self: Pin<&mut Self>);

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
    row_can_cancel: QStringList,
    loading: bool,
    error: QString,
    error_auth_stale: bool,
    action_error: QString,
    action_notice: QString,
    delete_target_id: QString,
    delete_target_name: QString,
    refresh_seq: i32,
    // ── the editor (E2.3) ──
    editor_open: bool,
    editor_is_new: bool,
    editor_job_id: QString,
    editor_loading: bool,
    editor_saving: bool,
    editor_dirty: bool,
    editor_name: QString,
    editor_schedule: QString,
    editor_prompt: QString,
    editor_deliver: QString,
    editor_skills: QString,
    editor_model: QString,
    editor_provider: QString,
    editor_base_url: QString,
    editor_script: QString,
    editor_workdir: QString,
    editor_timezone: QString,
    editor_grace_minutes: QString,
    editor_catch_up: QString,
    editor_no_agent: bool,
    editor_run_continuity: bool,
    editor_monitor_mode: QString,
    editor_monitor_script: QString,
    editor_monitor_url: QString,
    editor_schedule_error: QString,
    editor_error: QString,
    editor_blueprint_keys: QStringList,
    editor_blueprint_titles: QStringList,
    editor_blueprint_description: QString,
    editor_selected_blueprint_key: QString,
    editor_slot_names: QStringList,
    editor_slot_labels: QStringList,
    editor_slot_types: QStringList,
    editor_slot_options: QStringList,
    editor_slot_helps: QStringList,
    editor_slot_values: QStringList,
    editor_delivery_options: QStringList,
    editor_delivery_names: QStringList,
    debug_save_wire: QString,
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
            row_can_cancel: QStringList::default(),
            loading: false,
            error: QString::default(),
            error_auth_stale: false,
            action_error: QString::default(),
            action_notice: QString::default(),
            delete_target_id: QString::default(),
            delete_target_name: QString::default(),
            refresh_seq: 0,
            // The editor defaults (None-snapshot) — closed + blank.
            editor_open: false,
            editor_is_new: false,
            editor_job_id: QString::default(),
            editor_loading: false,
            editor_saving: false,
            editor_dirty: false,
            editor_name: QString::default(),
            editor_schedule: QString::default(),
            editor_prompt: QString::default(),
            editor_deliver: QString::default(),
            editor_skills: QString::default(),
            editor_model: QString::default(),
            editor_provider: QString::default(),
            editor_base_url: QString::default(),
            editor_script: QString::default(),
            editor_workdir: QString::default(),
            editor_timezone: QString::default(),
            editor_grace_minutes: QString::default(),
            editor_catch_up: QString::default(),
            editor_no_agent: false,
            editor_run_continuity: false,
            editor_monitor_mode: QString::default(),
            editor_monitor_script: QString::default(),
            editor_monitor_url: QString::default(),
            editor_schedule_error: QString::default(),
            editor_error: QString::default(),
            editor_blueprint_keys: QStringList::default(),
            editor_blueprint_titles: QStringList::default(),
            editor_blueprint_description: QString::default(),
            editor_selected_blueprint_key: QString::default(),
            editor_slot_names: QStringList::default(),
            editor_slot_labels: QStringList::default(),
            editor_slot_types: QStringList::default(),
            editor_slot_options: QStringList::default(),
            editor_slot_helps: QStringList::default(),
            editor_slot_values: QStringList::default(),
            editor_delivery_options: QStringList::default(),
            editor_delivery_names: QStringList::default(),
            debug_save_wire: QString::default(),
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
            rust.row_can_cancel = qsl_snap(snapshot.rows.iter().map(|r| r.can_cancel.to_string()));
            rust.loading = snapshot.loading;
            rust.error = QString::from(snapshot.error.as_str());
            rust.error_auth_stale = snapshot.error_auth_stale;
            rust.action_error = QString::from(snapshot.action_error.as_str());
            rust.action_notice = QString::from(snapshot.action_notice.as_str());
            rust.delete_target_id = QString::from(snapshot.delete_target_id.as_str());
            rust.delete_target_name = QString::from(snapshot.delete_target_name.as_str());
            rust.refresh_seq = i32::try_from(snapshot.refresh_seq).unwrap_or(i32::MAX);
            // The save-wire log is ENGINE-global (a closed editor does not
            // erase it; only a fixture re-start clears it).
            rust.debug_save_wire = QString::from(snapshot.save_wire.as_str());
            // ── the editor (None = closed: every field resets) ──
            match snapshot.editor {
                None => {
                    rust.editor_open = false;
                    rust.editor_is_new = false;
                    rust.editor_job_id = QString::default();
                    rust.editor_loading = false;
                    rust.editor_saving = false;
                    rust.editor_dirty = false;
                    rust.editor_name = QString::default();
                    rust.editor_schedule = QString::default();
                    rust.editor_prompt = QString::default();
                    rust.editor_deliver = QString::default();
                    rust.editor_skills = QString::default();
                    rust.editor_model = QString::default();
                    rust.editor_provider = QString::default();
                    rust.editor_base_url = QString::default();
                    rust.editor_script = QString::default();
                    rust.editor_workdir = QString::default();
                    rust.editor_timezone = QString::default();
                    rust.editor_grace_minutes = QString::default();
                    rust.editor_catch_up = QString::default();
                    rust.editor_no_agent = false;
                    rust.editor_run_continuity = false;
                    rust.editor_monitor_mode = QString::default();
                    rust.editor_monitor_script = QString::default();
                    rust.editor_monitor_url = QString::default();
                    rust.editor_schedule_error = QString::default();
                    rust.editor_error = QString::default();
                    rust.editor_blueprint_keys = QStringList::default();
                    rust.editor_blueprint_titles = QStringList::default();
                    rust.editor_blueprint_description = QString::default();
                    rust.editor_selected_blueprint_key = QString::default();
                    rust.editor_slot_names = QStringList::default();
                    rust.editor_slot_labels = QStringList::default();
                    rust.editor_slot_types = QStringList::default();
                    rust.editor_slot_options = QStringList::default();
                    rust.editor_slot_helps = QStringList::default();
                    rust.editor_slot_values = QStringList::default();
                    rust.editor_delivery_options = QStringList::default();
                    rust.editor_delivery_names = QStringList::default();
                }
                Some(editor) => {
                    rust.editor_open = editor.is_open;
                    rust.editor_is_new = editor.is_new;
                    rust.editor_job_id = QString::from(editor.job_id.as_str());
                    rust.editor_loading = editor.loading;
                    rust.editor_saving = editor.saving;
                    rust.editor_dirty = editor.dirty;
                    rust.editor_name = QString::from(editor.name.as_str());
                    rust.editor_schedule = QString::from(editor.schedule.as_str());
                    rust.editor_prompt = QString::from(editor.prompt.as_str());
                    rust.editor_deliver = QString::from(editor.deliver.as_str());
                    rust.editor_skills = QString::from(editor.skills.as_str());
                    rust.editor_model = QString::from(editor.model.as_str());
                    rust.editor_provider = QString::from(editor.provider.as_str());
                    rust.editor_base_url = QString::from(editor.base_url.as_str());
                    rust.editor_script = QString::from(editor.script.as_str());
                    rust.editor_workdir = QString::from(editor.workdir.as_str());
                    rust.editor_timezone = QString::from(editor.timezone.as_str());
                    rust.editor_grace_minutes = QString::from(editor.grace_minutes.as_str());
                    rust.editor_catch_up = QString::from(editor.catch_up.as_str());
                    rust.editor_no_agent = editor.no_agent;
                    rust.editor_run_continuity = editor.run_continuity;
                    rust.editor_monitor_mode = QString::from(editor.monitor_mode.as_str());
                    rust.editor_monitor_script = QString::from(editor.monitor_script.as_str());
                    rust.editor_monitor_url = QString::from(editor.monitor_url.as_str());
                    rust.editor_schedule_error = QString::from(editor.schedule_error.as_str());
                    rust.editor_error = QString::from(editor.error.as_str());
                    rust.editor_blueprint_keys = qsl_snap(editor.blueprint_keys.iter().cloned());
                    rust.editor_blueprint_titles =
                        qsl_snap(editor.blueprint_titles.iter().cloned());
                    rust.editor_blueprint_description =
                        QString::from(editor.blueprint_description.as_str());
                    rust.editor_selected_blueprint_key =
                        QString::from(editor.selected_blueprint_key.as_str());
                    rust.editor_slot_names = qsl_snap(editor.slot_names.iter().cloned());
                    rust.editor_slot_labels = qsl_snap(editor.slot_labels.iter().cloned());
                    rust.editor_slot_types = qsl_snap(editor.slot_types.iter().cloned());
                    rust.editor_slot_options = qsl_snap(editor.slot_options.iter().cloned());
                    rust.editor_slot_helps = qsl_snap(editor.slot_helps.iter().cloned());
                    rust.editor_slot_values = qsl_snap(editor.slot_values.iter().cloned());
                    rust.editor_delivery_options =
                        qsl_snap(editor.delivery_options.iter().cloned());
                    rust.editor_delivery_names = qsl_snap(editor.delivery_names.iter().cloned());
                }
            }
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

    pub fn cancel(mut self: Pin<&mut Self>, id: &QString) {
        self.as_ref().rust().engine.cancel(&id.to_string());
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

    // ── the editor invokables (E2.3) ─────────────────────────────────────

    pub fn open_editor_new(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.open_editor_new();
        self.as_mut().cron_changed();
    }

    pub fn open_editor(mut self: Pin<&mut Self>, id: &QString) {
        self.as_ref()
            .rust()
            .engine
            .open_editor_edit(&id.to_string());
        self.as_mut().cron_changed();
    }

    pub fn close_editor(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.close_editor();
        self.as_mut().cron_changed();
    }

    pub fn select_blueprint(mut self: Pin<&mut Self>, key: &QString) {
        // "" = the blank job (QML strings carry no null).
        let key = key.to_string();
        let key = if key.is_empty() { None } else { Some(key) };
        self.as_ref().rust().engine.select_blueprint(key);
        self.as_mut().cron_changed();
    }

    pub fn set_blueprint_value(mut self: Pin<&mut Self>, name: &QString, value: &QString) {
        self.as_ref()
            .rust()
            .engine
            .set_blueprint_value(&name.to_string(), &value.to_string());
        self.as_mut().cron_changed();
    }

    pub fn set_editor_field(mut self: Pin<&mut Self>, name: &QString, value: &QString) {
        self.as_ref()
            .rust()
            .engine
            .set_editor_field(&name.to_string(), &value.to_string());
        self.as_mut().cron_changed();
    }

    pub fn set_monitor_mode(mut self: Pin<&mut Self>, mode: &QString) {
        self.as_ref()
            .rust()
            .engine
            .set_monitor_mode(&mode.to_string());
        self.as_mut().cron_changed();
    }

    pub fn toggle_no_agent(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.toggle_no_agent();
        self.as_mut().cron_changed();
    }

    pub fn toggle_run_continuity(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.toggle_run_continuity();
        self.as_mut().cron_changed();
    }

    pub fn save_editor(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.save_editor();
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
