//! E3.6 Model bridge — the QObject wiring the model engine into QML.
//!
//! Split mirrors config_bridge.rs (E3.4): ALL logic lives in the Qt-free
//! engine ([`crate::model`]); this file only binds engine snapshots to Qt
//! properties and forwards GUI-side commands. Rows render from parallel
//! QStringList properties (no list-model surface in cxx-qt 0.10); boolean
//! row values ride as `"true"`/`"false"` strings.
//!
//! Every property and invokable carries an explicit `cxx_name` (locked
//! rule). The engine snapshot pump runs on the GUI thread via the page's
//! Timer → `pumpModelSettings`.

use core::pin::Pin;
use cxx_qt::CxxQtType;
use cxx_qt_lib::{QString, QStringList};
use std::sync::{Arc, Mutex};

use crate::model::{ModelEngine, ModelEngineConfig, ModelSnapshot};

/// The bridge definition for the model QObject.
#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        /// A Qt Core UTF-16 string.
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qstringlist.h");
        /// A Qt Core list of strings (rows into QML).
        type QStringList = cxx_qt_lib::QStringList;
    }

    extern "RustQt" {
        /// Model section state + the engine handle (card E3.6).
        #[qobject]
        #[qml_element]
        // ── active model info ──
        #[qproperty(QString, info_model, cxx_name = "infoModel", READ, NOTIFY = model_changed)]
        #[qproperty(QString, info_context, cxx_name = "infoContext", READ, NOTIFY = model_changed)]
        #[qproperty(QString, info_capabilities, cxx_name = "infoCapabilities", READ, NOTIFY = model_changed)]
        // ── worker profile + main model ──
        #[qproperty(QString, profile_name, cxx_name = "profileName", READ, NOTIFY = model_changed)]
        #[qproperty(QString, profile_model, cxx_name = "profileModel", READ, NOTIFY = model_changed)]
        #[qproperty(QString, main_line, cxx_name = "mainLine", READ, NOTIFY = model_changed)]
        #[qproperty(QString, main_provider, cxx_name = "mainProvider", READ, NOTIFY = model_changed)]
        #[qproperty(QString, main_model, cxx_name = "mainModel", READ, NOTIFY = model_changed)]
        // ── auxiliary rows (six fixed, parallel) ──
        #[qproperty(QStringList, aux_keys, cxx_name = "auxKeys", READ, NOTIFY = model_changed)]
        #[qproperty(QStringList, aux_labels, cxx_name = "auxLabels", READ, NOTIFY = model_changed)]
        #[qproperty(QStringList, aux_hints, cxx_name = "auxHints", READ, NOTIFY = model_changed)]
        #[qproperty(QStringList, aux_values, cxx_name = "auxValues", READ, NOTIFY = model_changed)]
        #[qproperty(QStringList, aux_auto, cxx_name = "auxAuto", READ, NOTIFY = model_changed)]
        #[qproperty(QString, aux_summary, cxx_name = "auxSummary", READ, NOTIFY = model_changed)]
        // ── MoA: summary (saved) + editor (draft) ──
        #[qproperty(bool, moa_present, cxx_name = "moaPresent", READ, NOTIFY = model_changed)]
        #[qproperty(QString, moa_summary, cxx_name = "moaSummary", READ, NOTIFY = model_changed)]
        #[qproperty(bool, moa_dirty, cxx_name = "moaDirty", READ, NOTIFY = model_changed)]
        #[qproperty(QStringList, moa_presets, cxx_name = "moaPresets", READ, NOTIFY = model_changed)]
        #[qproperty(QString, moa_selected, cxx_name = "moaSelected", READ, NOTIFY = model_changed)]
        #[qproperty(QString, moa_default, cxx_name = "moaDefault", READ, NOTIFY = model_changed)]
        #[qproperty(bool, moa_enabled, cxx_name = "moaEnabled", READ, NOTIFY = model_changed)]
        #[qproperty(QStringList, moa_ref_rows, cxx_name = "moaRefRows", READ, NOTIFY = model_changed)]
        #[qproperty(QString, moa_aggregator, cxx_name = "moaAggregator", READ, NOTIFY = model_changed)]
        #[qproperty(QString, moa_reference_temperature, cxx_name = "moaReferenceTemperature", READ, NOTIFY = model_changed)]
        #[qproperty(QString, moa_aggregator_temperature, cxx_name = "moaAggregatorTemperature", READ, NOTIFY = model_changed)]
        #[qproperty(QString, moa_reference_timeout, cxx_name = "moaReferenceTimeout", READ, NOTIFY = model_changed)]
        #[qproperty(QString, moa_max_tokens, cxx_name = "moaMaxTokens", READ, NOTIFY = model_changed)]
        #[qproperty(QString, moa_degraded_policy, cxx_name = "moaDegradedPolicy", READ, NOTIFY = model_changed)]
        #[qproperty(QString, moa_fanout, cxx_name = "moaFanout", READ, NOTIFY = model_changed)]
        // ── catalog + picker ──
        #[qproperty(QStringList, provider_slugs, cxx_name = "providerSlugs", READ, NOTIFY = model_changed)]
        #[qproperty(QStringList, provider_names, cxx_name = "providerNames", READ, NOTIFY = model_changed)]
        #[qproperty(QString, picker_target_key, cxx_name = "pickerTargetKey", READ, NOTIFY = model_changed)]
        #[qproperty(QString, picker_target_label, cxx_name = "pickerTargetLabel", READ, NOTIFY = model_changed)]
        #[qproperty(QString, picker_provider, cxx_name = "pickerProvider", READ, NOTIFY = model_changed)]
        #[qproperty(QString, picker_query, cxx_name = "pickerQuery", READ, NOTIFY = model_changed)]
        #[qproperty(QStringList, picker_row_providers, cxx_name = "pickerRowProviders", READ, NOTIFY = model_changed)]
        #[qproperty(QStringList, picker_row_provider_names, cxx_name = "pickerRowProviderNames", READ, NOTIFY = model_changed)]
        #[qproperty(QStringList, picker_row_models, cxx_name = "pickerRowModels", READ, NOTIFY = model_changed)]
        #[qproperty(QStringList, picker_row_cues, cxx_name = "pickerRowCues", READ, NOTIFY = model_changed)]
        #[qproperty(QStringList, picker_row_usage_texts, cxx_name = "pickerRowUsageTexts", READ, NOTIFY = model_changed)]
        #[qproperty(QStringList, picker_row_usage_levels, cxx_name = "pickerRowUsageLevels", READ, NOTIFY = model_changed)]
        #[qproperty(bool, daybreak_listed, cxx_name = "daybreakListed", READ, NOTIFY = model_changed)]
        #[qproperty(bool, daybreak_enabled, cxx_name = "daybreakEnabled", READ, NOTIFY = model_changed)]
        #[qproperty(bool, confirm_required, cxx_name = "confirmRequired", READ, NOTIFY = model_changed)]
        #[qproperty(QString, confirm_message, cxx_name = "confirmMessage", READ, NOTIFY = model_changed)]
        // ── loading/busy flags, error + toast surface ──
        #[qproperty(bool, loading, READ, NOTIFY = model_changed)]
        #[qproperty(bool, catalog_loading, cxx_name = "catalogLoading", READ, NOTIFY = model_changed)]
        #[qproperty(bool, busy, READ, NOTIFY = model_changed)]
        #[qproperty(QString, error, READ, NOTIFY = model_changed)]
        #[qproperty(bool, error_auth_stale, cxx_name = "errorAuthStale", READ, NOTIFY = model_changed)]
        #[qproperty(QString, toast, READ, NOTIFY = model_changed)]
        // ── completed loads + the last write call (smoke proof) ──
        #[qproperty(i32, refresh_seq, cxx_name = "refreshSeq", READ, NOTIFY = model_changed)]
        #[qproperty(QString, last_write_call, cxx_name = "lastWriteCall", READ, NOTIFY = model_changed)]
        type ModelSettings = super::ModelSettingsRust;

        /// Shared property-change notification for every property above.
        #[qsignal]
        #[cxx_name = "modelChanged"]
        fn model_changed(self: Pin<&mut Self>);

        /// Snapshot pump: drains engine snapshots onto the properties (the
        /// page's 33 ms Timer calls it; all Qt mutations stay on the GUI
        /// thread).
        #[qinvokable]
        #[cxx_name = "pumpModelSettings"]
        fn pump_model_settings(self: Pin<&mut Self>);

        /// Attach to a saved connection profile (empty id = the selected one).
        #[qinvokable]
        #[cxx_name = "activate"]
        fn activate(self: Pin<&mut Self>, profile_id: &QString);

        /// Full load. `forceCatalog` refetches the provider catalog (manual
        /// refresh); a plain visit passes false.
        #[qinvokable]
        #[cxx_name = "refresh"]
        fn refresh(self: Pin<&mut Self>, force_catalog: bool);

        /// Point the picker at `main`, `profile`, `aux:<task>`,
        /// `moa-ref:<index>` or `moa-agg`.
        #[qinvokable]
        #[cxx_name = "openPicker"]
        fn open_picker(self: Pin<&mut Self>, target: &QString);

        /// Back to the default `profile` target.
        #[qinvokable]
        #[cxx_name = "closePicker"]
        fn close_picker(self: Pin<&mut Self>);

        /// Provider filter for the catalog (empty = all providers).
        #[qinvokable]
        #[cxx_name = "setPickerProvider"]
        fn set_picker_provider(self: Pin<&mut Self>, slug: &QString);

        /// Free-text catalog filter.
        #[qinvokable]
        #[cxx_name = "setPickerQuery"]
        fn set_picker_query(self: Pin<&mut Self>, query: &QString);

        /// A catalog click: applies to the current picker target.
        #[qinvokable]
        #[cxx_name = "pick"]
        fn pick(self: Pin<&mut Self>, provider: &QString, model: &QString);

        /// Confirm the expensive main-model assignment.
        #[qinvokable]
        #[cxx_name = "confirmExpensive"]
        fn confirm_expensive(self: Pin<&mut Self>);

        /// Cancel the expensive main-model assignment.
        #[qinvokable]
        #[cxx_name = "dismissExpensive"]
        fn dismiss_expensive(self: Pin<&mut Self>);

        /// Reset every aux task to auto.
        #[qinvokable]
        #[cxx_name = "resetAux"]
        fn reset_aux(self: Pin<&mut Self>);

        /// Select a MoA preset in the editor.
        #[qinvokable]
        #[cxx_name = "moaSelectPreset"]
        fn moa_select_preset(self: Pin<&mut Self>, name: &QString);

        /// Make the selected preset the default.
        #[qinvokable]
        #[cxx_name = "moaSetDefault"]
        fn moa_set_default(self: Pin<&mut Self>);

        /// Add a preset seeded from the selected one.
        #[qinvokable]
        #[cxx_name = "moaAddPreset"]
        fn moa_add_preset(self: Pin<&mut Self>, name: &QString);

        /// Delete the selected preset (refused for the last one).
        #[qinvokable]
        #[cxx_name = "moaDeletePreset"]
        fn moa_delete_preset(self: Pin<&mut Self>);

        /// Enable or disable the selected preset.
        #[qinvokable]
        #[cxx_name = "moaSetEnabled"]
        fn moa_set_enabled(self: Pin<&mut Self>, enabled: bool);

        /// Append a reference slot (a copy of the aggregator).
        #[qinvokable]
        #[cxx_name = "moaAddReference"]
        fn moa_add_reference(self: Pin<&mut Self>);

        /// Remove one reference slot (refused for the last one).
        #[qinvokable]
        #[cxx_name = "moaRemoveReference"]
        fn moa_remove_reference(self: Pin<&mut Self>, index: i32);

        /// Edit one preset field (see `model::moa_set_field` names).
        #[qinvokable]
        #[cxx_name = "moaSetField"]
        fn moa_set_field(self: Pin<&mut Self>, field: &QString, text: &QString);

        /// Throw the MoA draft away.
        #[qinvokable]
        #[cxx_name = "moaDiscard"]
        fn moa_discard(self: Pin<&mut Self>);

        /// PUT the whole MoA config.
        #[qinvokable]
        #[cxx_name = "moaSave"]
        fn moa_save(self: Pin<&mut Self>);

        /// Profile-wide Daybreak switch (`config.set` key `daybreak`).
        #[qinvokable]
        #[cxx_name = "setDaybreak"]
        fn set_daybreak(self: Pin<&mut Self>, on: bool);

        /// --settingssmoke only: canned fixture REST, in-memory.
        #[qinvokable]
        #[cxx_name = "startModelFixture"]
        fn start_model_fixture(self: Pin<&mut Self>);
    }
}

/// Rust state behind the `ModelSettings` QObject. Property fields ARE the
/// storage.
pub struct ModelSettingsRust {
    info_model: QString,
    info_context: QString,
    info_capabilities: QString,
    profile_name: QString,
    profile_model: QString,
    main_line: QString,
    main_provider: QString,
    main_model: QString,
    aux_keys: QStringList,
    aux_labels: QStringList,
    aux_hints: QStringList,
    aux_values: QStringList,
    aux_auto: QStringList,
    aux_summary: QString,
    moa_present: bool,
    moa_summary: QString,
    moa_dirty: bool,
    moa_presets: QStringList,
    moa_selected: QString,
    moa_default: QString,
    moa_enabled: bool,
    moa_ref_rows: QStringList,
    moa_aggregator: QString,
    moa_reference_temperature: QString,
    moa_aggregator_temperature: QString,
    moa_reference_timeout: QString,
    moa_max_tokens: QString,
    moa_degraded_policy: QString,
    moa_fanout: QString,
    provider_slugs: QStringList,
    provider_names: QStringList,
    picker_target_key: QString,
    picker_target_label: QString,
    picker_provider: QString,
    picker_query: QString,
    picker_row_providers: QStringList,
    picker_row_provider_names: QStringList,
    picker_row_models: QStringList,
    picker_row_cues: QStringList,
    picker_row_usage_texts: QStringList,
    picker_row_usage_levels: QStringList,
    daybreak_listed: bool,
    daybreak_enabled: bool,
    confirm_required: bool,
    confirm_message: QString,
    loading: bool,
    catalog_loading: bool,
    busy: bool,
    error: QString,
    error_auth_stale: bool,
    toast: QString,
    refresh_seq: i32,
    last_write_call: QString,
    /// Owned model engine (tokio sidecar + mpsc snapshot endpoint).
    engine: ModelEngine,
    /// Snapshot channel drained by `pump_model_settings` on the GUI thread.
    engine_rx: Arc<Mutex<std::sync::mpsc::Receiver<ModelSnapshot>>>,
}

impl Default for ModelSettingsRust {
    fn default() -> Self {
        let engine = ModelEngine::with_config(ModelEngineConfig::default());
        let engine_rx = engine.receiver();
        Self {
            info_model: QString::default(),
            info_context: QString::default(),
            info_capabilities: QString::default(),
            profile_name: QString::default(),
            profile_model: QString::default(),
            main_line: QString::default(),
            main_provider: QString::default(),
            main_model: QString::default(),
            aux_keys: QStringList::default(),
            aux_labels: QStringList::default(),
            aux_hints: QStringList::default(),
            aux_values: QStringList::default(),
            aux_auto: QStringList::default(),
            aux_summary: QString::default(),
            moa_present: false,
            moa_summary: QString::default(),
            moa_dirty: false,
            moa_presets: QStringList::default(),
            moa_selected: QString::default(),
            moa_default: QString::default(),
            moa_enabled: false,
            moa_ref_rows: QStringList::default(),
            moa_aggregator: QString::default(),
            moa_reference_temperature: QString::default(),
            moa_aggregator_temperature: QString::default(),
            moa_reference_timeout: QString::default(),
            moa_max_tokens: QString::default(),
            moa_degraded_policy: QString::default(),
            moa_fanout: QString::default(),
            provider_slugs: QStringList::default(),
            provider_names: QStringList::default(),
            picker_target_key: QString::default(),
            picker_target_label: QString::default(),
            picker_provider: QString::default(),
            picker_query: QString::default(),
            picker_row_providers: QStringList::default(),
            picker_row_provider_names: QStringList::default(),
            picker_row_models: QStringList::default(),
            picker_row_cues: QStringList::default(),
            picker_row_usage_texts: QStringList::default(),
            picker_row_usage_levels: QStringList::default(),
            daybreak_listed: false,
            daybreak_enabled: false,
            confirm_required: false,
            confirm_message: QString::default(),
            loading: false,
            catalog_loading: false,
            busy: false,
            error: QString::default(),
            error_auth_stale: false,
            toast: QString::default(),
            refresh_seq: 0,
            last_write_call: QString::default(),
            engine,
            engine_rx,
        }
    }
}

impl qobject::ModelSettings {
    // ── invokables ───────────────────────────────────────────────────────

    pub fn pump_model_settings(mut self: Pin<&mut Self>) {
        let newest = {
            let rx = self.as_ref().rust().engine_rx.clone();
            let guard = rx.lock().expect("model engine receiver mutex poisoned");
            let mut last: Option<ModelSnapshot> = None;
            while let Ok(snapshot) = guard.try_recv() {
                last = Some(snapshot);
            }
            last
        };
        let Some(snap) = newest else {
            return;
        };
        self.as_mut().rust_set(|rust| {
            rust.info_model = QString::from(snap.info_model.as_str());
            rust.info_context = QString::from(snap.info_context.as_str());
            rust.info_capabilities = QString::from(snap.info_capabilities.as_str());
            rust.profile_name = QString::from(snap.profile_name.as_str());
            rust.profile_model = QString::from(snap.profile_model.as_str());
            rust.main_line = QString::from(snap.main_line.as_str());
            rust.main_provider = QString::from(snap.main_provider.as_str());
            rust.main_model = QString::from(snap.main_model.as_str());
            rust.aux_keys = qsl_snap(snap.aux_keys.iter().cloned());
            rust.aux_labels = qsl_snap(snap.aux_labels.iter().cloned());
            rust.aux_hints = qsl_snap(snap.aux_hints.iter().cloned());
            rust.aux_values = qsl_snap(snap.aux_values.iter().cloned());
            rust.aux_auto = qsl_snap(snap.aux_auto.iter().map(|b| b.to_string()));
            rust.aux_summary = QString::from(snap.aux_summary.as_str());
            rust.moa_present = snap.moa_present;
            rust.moa_summary = QString::from(snap.moa_summary.as_str());
            rust.moa_dirty = snap.moa_dirty;
            rust.moa_presets = qsl_snap(snap.moa_presets.iter().cloned());
            rust.moa_selected = QString::from(snap.moa_selected.as_str());
            rust.moa_default = QString::from(snap.moa_default.as_str());
            rust.moa_enabled = snap.moa_enabled;
            rust.moa_ref_rows = qsl_snap(snap.moa_ref_rows.iter().cloned());
            rust.moa_aggregator = QString::from(snap.moa_aggregator.as_str());
            rust.moa_reference_temperature = QString::from(snap.moa_reference_temperature.as_str());
            rust.moa_aggregator_temperature =
                QString::from(snap.moa_aggregator_temperature.as_str());
            rust.moa_reference_timeout = QString::from(snap.moa_reference_timeout.as_str());
            rust.moa_max_tokens = QString::from(snap.moa_max_tokens.as_str());
            rust.moa_degraded_policy = QString::from(snap.moa_degraded_policy.as_str());
            rust.moa_fanout = QString::from(snap.moa_fanout.as_str());
            rust.provider_slugs = qsl_snap(snap.provider_slugs.iter().cloned());
            rust.provider_names = qsl_snap(snap.provider_names.iter().cloned());
            rust.picker_target_key = QString::from(snap.picker_target_key.as_str());
            rust.picker_target_label = QString::from(snap.picker_target_label.as_str());
            rust.picker_provider = QString::from(snap.picker_provider.as_str());
            rust.picker_query = QString::from(snap.picker_query.as_str());
            rust.picker_row_providers =
                qsl_snap(snap.picker_rows.iter().map(|r| r.provider.clone()));
            rust.picker_row_provider_names =
                qsl_snap(snap.picker_rows.iter().map(|r| r.provider_name.clone()));
            rust.picker_row_models = qsl_snap(snap.picker_rows.iter().map(|r| r.model.clone()));
            rust.picker_row_cues = qsl_snap(snap.picker_rows.iter().map(|r| r.cues.clone()));
            rust.picker_row_usage_texts =
                qsl_snap(snap.picker_rows.iter().map(|r| r.usage_text.clone()));
            rust.picker_row_usage_levels =
                qsl_snap(snap.picker_rows.iter().map(|r| r.usage_level.clone()));
            rust.daybreak_listed = snap.daybreak_listed;
            rust.daybreak_enabled = snap.daybreak_enabled;
            rust.confirm_required = snap.confirm_required;
            rust.confirm_message = QString::from(snap.confirm_message.as_str());
            rust.loading = snap.loading;
            rust.catalog_loading = snap.catalog_loading;
            rust.busy = snap.busy;
            rust.error = QString::from(snap.error.as_str());
            rust.error_auth_stale = snap.error_auth_stale;
            rust.toast = QString::from(snap.toast.as_str());
            rust.refresh_seq = i32::try_from(snap.refresh_seq).unwrap_or(i32::MAX);
            rust.last_write_call = QString::from(snap.last_write_call.as_str());
        });
        self.as_mut().model_changed();
    }

    pub fn activate(mut self: Pin<&mut Self>, profile_id: &QString) {
        self.as_ref()
            .rust()
            .engine
            .activate(&profile_id.to_string());
        self.as_mut().model_changed();
    }

    pub fn refresh(mut self: Pin<&mut Self>, force_catalog: bool) {
        self.as_ref().rust().engine.load(force_catalog);
        self.as_mut().model_changed();
    }

    pub fn open_picker(mut self: Pin<&mut Self>, target: &QString) {
        self.as_ref().rust().engine.open_picker(&target.to_string());
        self.as_mut().model_changed();
    }

    pub fn close_picker(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.close_picker();
        self.as_mut().model_changed();
    }

    pub fn set_picker_provider(mut self: Pin<&mut Self>, slug: &QString) {
        self.as_ref()
            .rust()
            .engine
            .set_picker_provider(&slug.to_string());
        self.as_mut().model_changed();
    }

    pub fn set_picker_query(mut self: Pin<&mut Self>, query: &QString) {
        self.as_ref()
            .rust()
            .engine
            .set_picker_query(&query.to_string());
        self.as_mut().model_changed();
    }

    pub fn pick(mut self: Pin<&mut Self>, provider: &QString, model: &QString) {
        self.as_ref()
            .rust()
            .engine
            .pick(&provider.to_string(), &model.to_string());
        self.as_mut().model_changed();
    }

    pub fn confirm_expensive(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.confirm_expensive();
        self.as_mut().model_changed();
    }

    pub fn dismiss_expensive(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.dismiss_expensive();
        self.as_mut().model_changed();
    }

    pub fn reset_aux(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.reset_aux();
        self.as_mut().model_changed();
    }

    pub fn moa_select_preset(mut self: Pin<&mut Self>, name: &QString) {
        self.as_ref()
            .rust()
            .engine
            .moa_select_preset(&name.to_string());
        self.as_mut().model_changed();
    }

    pub fn moa_set_default(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.moa_set_default();
        self.as_mut().model_changed();
    }

    pub fn moa_add_preset(mut self: Pin<&mut Self>, name: &QString) {
        self.as_ref()
            .rust()
            .engine
            .moa_add_preset(&name.to_string());
        self.as_mut().model_changed();
    }

    pub fn moa_delete_preset(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.moa_delete_preset();
        self.as_mut().model_changed();
    }

    pub fn moa_set_enabled(mut self: Pin<&mut Self>, enabled: bool) {
        self.as_ref().rust().engine.moa_set_enabled(enabled);
        self.as_mut().model_changed();
    }

    pub fn moa_add_reference(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.moa_add_reference();
        self.as_mut().model_changed();
    }

    pub fn moa_remove_reference(mut self: Pin<&mut Self>, index: i32) {
        // A negative index can never name a slot: refuse it at the edge.
        if let Ok(index) = usize::try_from(index) {
            self.as_ref().rust().engine.moa_remove_reference(index);
        }
        self.as_mut().model_changed();
    }

    pub fn moa_set_field(mut self: Pin<&mut Self>, field: &QString, text: &QString) {
        self.as_ref()
            .rust()
            .engine
            .moa_set_field(&field.to_string(), &text.to_string());
        self.as_mut().model_changed();
    }

    pub fn moa_discard(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.moa_discard();
        self.as_mut().model_changed();
    }

    pub fn moa_save(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.moa_save();
        self.as_mut().model_changed();
    }

    pub fn set_daybreak(mut self: Pin<&mut Self>, on: bool) {
        self.as_ref().rust().engine.set_daybreak(on);
        self.as_mut().model_changed();
    }

    pub fn start_model_fixture(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.start_fixture();
        self.as_mut().model_changed();
    }

    // ── helper (GUI thread only) ─────────────────────────────────────────

    fn rust_set(mut self: Pin<&mut Self>, f: impl FnOnce(&mut ModelSettingsRust)) {
        f(self.as_mut().rust_mut().get_mut());
    }
}

fn qsl_snap(items: impl IntoIterator<Item = String>) -> QStringList {
    items.into_iter().map(QString::from).collect()
}
