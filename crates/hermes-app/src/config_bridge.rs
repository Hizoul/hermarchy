//! E3.4 Config bridge — the QObject wiring the config engine into QML.
//!
//! Split mirrors T8/E1.2/E1.4: ALL logic lives in the Qt-free engine
//! ([`crate::config`]); this file only binds engine snapshots to Qt
//! properties and forwards GUI-side commands. Rows render from card-locked
//! PARALLEL QStringList properties (cxx-qt 0.10 has no list-model surface —
//! cron/sessions/logs bridge decision); bool-valued rows ride as
//! `"true"`/`"false"` strings (`cron_bridge.rs` `rowCanPause` precedent).
//!
//! Value-edit coercion (desktop delta from mobile's typed Compose
//! controls, protocol-notes): QML always sends the edited text; this
//! bridge looks the row's schema `fieldType` up in the CURRENT snapshot
//! and calls [`crate::config::coerce_input`] before handing the typed
//! [`serde_json::Value`] to the engine.

use core::pin::Pin;
use cxx_qt::CxxQtType;
use cxx_qt_lib::{QString, QStringList};
use std::sync::{Arc, Mutex};

use crate::config::{ConfigEngine, ConfigEngineConfig, ConfigSnapshot, coerce_input};

/// The bridge definition for the config QObject.
#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        /// A Qt Core UTF-16 string.
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qstringlist.h");
        /// A Qt Core list of strings (config rows into QML).
        type QStringList = cxx_qt_lib::QStringList;
    }

    extern "RustQt" {
        /// Config section state + the engine handle (card E3.4).
        #[qobject]
        #[qml_element]
        // ── categories (schema category_order + a trailing "Other") ──
        #[qproperty(QStringList, categories, READ, NOTIFY = config_changed)]
        #[qproperty(QString, active_category, cxx_name = "activeCategory", READ, NOTIFY = config_changed)]
        #[qproperty(QString, search_query, cxx_name = "searchQuery", READ, NOTIFY = config_changed)]
        // ── the filtered row view: parallel arrays ──
        #[qproperty(QStringList, row_keys, cxx_name = "rowKeys", READ, NOTIFY = config_changed)]
        #[qproperty(QStringList, row_labels, cxx_name = "rowLabels", READ, NOTIFY = config_changed)]
        #[qproperty(QStringList, row_values, cxx_name = "rowValues", READ, NOTIFY = config_changed)]
        #[qproperty(
            QStringList,
            row_field_types,
            cxx_name = "rowFieldTypes",
            READ,
            NOTIFY = config_changed
        )]
        #[qproperty(
            QStringList,
            row_modified,
            cxx_name = "rowModified",
            READ,
            NOTIFY = config_changed
        )]
        #[qproperty(
            QStringList,
            row_uncovered,
            cxx_name = "rowUncovered",
            READ,
            NOTIFY = config_changed
        )]
        #[qproperty(
            QStringList,
            row_clearable,
            cxx_name = "rowClearable",
            READ,
            NOTIFY = config_changed
        )]
        #[qproperty(
            bool,
            has_pending_changes,
            cxx_name = "hasPendingChanges",
            READ,
            NOTIFY = config_changed
        )]
        // ── raw YAML editor ──
        #[qproperty(bool, yaml_mode, cxx_name = "yamlMode", READ, NOTIFY = config_changed)]
        #[qproperty(QString, yaml_text, cxx_name = "yamlText", READ, NOTIFY = config_changed)]
        #[qproperty(QString, yaml_path, cxx_name = "yamlPath", READ, NOTIFY = config_changed)]
        // ── loading/saving flags ──
        #[qproperty(bool, loading, READ, NOTIFY = config_changed)]
        #[qproperty(bool, saving, READ, NOTIFY = config_changed)]
        #[qproperty(bool, yaml_loading, cxx_name = "yamlLoading", READ, NOTIFY = config_changed)]
        #[qproperty(bool, yaml_saving, cxx_name = "yamlSaving", READ, NOTIFY = config_changed)]
        // ── error/toast surface ──
        #[qproperty(QString, error, READ, NOTIFY = config_changed)]
        #[qproperty(
            bool,
            error_auth_stale,
            cxx_name = "errorAuthStale",
            READ,
            NOTIFY = config_changed
        )]
        #[qproperty(QString, toast, READ, NOTIFY = config_changed)]
        // ── completed GET fetches + the last write call (smoke proof) ──
        #[qproperty(i32, refresh_seq, cxx_name = "refreshSeq", READ, NOTIFY = config_changed)]
        #[qproperty(
            QString,
            last_write_call,
            cxx_name = "lastWriteCall",
            READ,
            NOTIFY = config_changed
        )]
        type Config = super::ConfigRust;

        /// Shared property-change notification for every property above.
        #[qsignal]
        #[cxx_name = "configChanged"]
        fn config_changed(self: Pin<&mut Self>);

        /// Snapshot pump: drains engine snapshots onto the properties (the
        /// shell's 33 ms Timer calls it; all Qt mutations stay on the GUI
        /// thread).
        #[qinvokable]
        #[cxx_name = "pumpConfig"]
        fn pump_config(self: Pin<&mut Self>);

        /// Attach to a saved connection profile (empty id = the selected
        /// profile; secrets never cross this boundary).
        #[qinvokable]
        #[cxx_name = "activate"]
        fn activate(self: Pin<&mut Self>, profile_id: &QString);

        /// Fresh load (explicit retry / screen visit).
        #[qinvokable]
        #[cxx_name = "refresh"]
        fn refresh(self: Pin<&mut Self>);

        /// One field edit, pending until Save; `value_text` is coerced
        /// through the row's schema type before reaching the engine.
        #[qinvokable]
        #[cxx_name = "setField"]
        fn set_field(self: Pin<&mut Self>, key: &QString, value_text: &QString);

        /// Reset ONE field to its default (pending until Save).
        #[qinvokable]
        #[cxx_name = "resetField"]
        fn reset_field(self: Pin<&mut Self>, key: &QString);

        /// Clear a clearable field to blank (pending until Save).
        #[qinvokable]
        #[cxx_name = "clearField"]
        fn clear_field(self: Pin<&mut Self>, key: &QString);

        /// Select the active category tab.
        #[qinvokable]
        #[cxx_name = "setActiveCategory"]
        fn set_active_category(self: Pin<&mut Self>, category: &QString);

        /// Set the client-side search filter (pure view change).
        #[qinvokable]
        #[cxx_name = "setSearchQuery"]
        fn set_search_query(self: Pin<&mut Self>, query: &QString);

        /// Enter/leave the raw YAML editor (entering fetches the raw text).
        #[qinvokable]
        #[cxx_name = "toggleYamlMode"]
        fn toggle_yaml_mode(self: Pin<&mut Self>);

        /// Edit the raw YAML editor's buffer (no fetch).
        #[qinvokable]
        #[cxx_name = "setYamlText"]
        fn set_yaml_text(self: Pin<&mut Self>, text: &QString);

        /// PUT the changed keys only, then re-GET the saved config.
        #[qinvokable]
        #[cxx_name = "saveConfig"]
        fn save_config(self: Pin<&mut Self>);

        /// PUT the raw YAML text, then re-GET the saved config. A
        /// validation failure keeps the editor content untouched.
        #[qinvokable]
        #[cxx_name = "saveYamlConfig"]
        fn save_yaml_config(self: Pin<&mut Self>);

        /// Reset every field of one category to its default (pending
        /// until Save).
        #[qinvokable]
        #[cxx_name = "resetCategoryToDefaults"]
        fn reset_category_to_defaults(self: Pin<&mut Self>, category: &QString);

        /// --settingssmoke only: canned fixture REST, in-memory (no
        /// sockets, no stores).
        #[qinvokable]
        #[cxx_name = "startConfigFixture"]
        fn start_config_fixture(self: Pin<&mut Self>);

        /// --settingssmoke only: flip the fixture's raw-save outcome so
        /// the "invalid raw keeps content" leg can exercise a real
        /// failure.
        #[qinvokable]
        #[cxx_name = "fixtureSetRawSaveFails"]
        fn fixture_set_raw_save_fails(self: Pin<&mut Self>, fails: bool);
    }
}

/// Rust state behind the `Config` QObject. Property fields ARE the storage.
pub struct ConfigRust {
    categories: QStringList,
    active_category: QString,
    search_query: QString,
    row_keys: QStringList,
    row_labels: QStringList,
    row_values: QStringList,
    row_field_types: QStringList,
    row_modified: QStringList,
    row_uncovered: QStringList,
    row_clearable: QStringList,
    has_pending_changes: bool,
    yaml_mode: bool,
    yaml_text: QString,
    yaml_path: QString,
    loading: bool,
    saving: bool,
    yaml_loading: bool,
    yaml_saving: bool,
    error: QString,
    error_auth_stale: bool,
    toast: QString,
    refresh_seq: i32,
    last_write_call: QString,
    /// Owned config engine (tokio sidecar + mpsc snapshot endpoint).
    engine: ConfigEngine,
    /// Snapshot channel drained by `pump_config` on the GUI thread.
    engine_rx: Arc<Mutex<std::sync::mpsc::Receiver<ConfigSnapshot>>>,
    /// Field types by key, mirrored off the latest snapshot — `set_field`
    /// looks a key up here to coerce the edited text (GUI-thread only, not
    /// a Qt property: QML never reads this directly).
    field_types: std::collections::HashMap<String, Option<String>>,
}

impl Default for ConfigRust {
    fn default() -> Self {
        let engine = ConfigEngine::with_config(ConfigEngineConfig::default());
        let engine_rx = engine.receiver();
        Self {
            categories: QStringList::default(),
            active_category: QString::default(),
            search_query: QString::default(),
            row_keys: QStringList::default(),
            row_labels: QStringList::default(),
            row_values: QStringList::default(),
            row_field_types: QStringList::default(),
            row_modified: QStringList::default(),
            row_uncovered: QStringList::default(),
            row_clearable: QStringList::default(),
            has_pending_changes: false,
            yaml_mode: false,
            yaml_text: QString::default(),
            yaml_path: QString::default(),
            loading: false,
            saving: false,
            yaml_loading: false,
            yaml_saving: false,
            error: QString::default(),
            error_auth_stale: false,
            toast: QString::default(),
            refresh_seq: 0,
            last_write_call: QString::default(),
            engine,
            engine_rx,
            field_types: std::collections::HashMap::new(),
        }
    }
}

impl qobject::Config {
    // ── invokables ───────────────────────────────────────────────────────

    pub fn pump_config(mut self: Pin<&mut Self>) {
        let newest = {
            let rx = self.as_ref().rust().engine_rx.clone();
            let guard = rx.lock().expect("config engine receiver mutex poisoned");
            let mut last: Option<ConfigSnapshot> = None;
            while let Ok(snapshot) = guard.try_recv() {
                last = Some(snapshot);
            }
            last
        };
        let Some(snapshot) = newest else {
            return;
        };
        self.as_mut().rust_set(|rust| {
            rust.categories = qsl_snap(snapshot.categories.iter().cloned());
            rust.active_category = QString::from(snapshot.active_category.as_str());
            rust.search_query = QString::from(snapshot.search_query.as_str());
            rust.row_keys = qsl_snap(snapshot.rows.iter().map(|r| r.key.clone()));
            rust.row_labels = qsl_snap(snapshot.rows.iter().map(|r| r.label.clone()));
            rust.row_values = qsl_snap(snapshot.rows.iter().map(|r| r.value_text.clone()));
            rust.row_field_types = qsl_snap(
                snapshot
                    .rows
                    .iter()
                    .map(|r| r.field_type.clone().unwrap_or_default()),
            );
            rust.row_modified = qsl_snap(snapshot.rows.iter().map(|r| r.modified.to_string()));
            rust.row_uncovered = qsl_snap(snapshot.rows.iter().map(|r| r.uncovered.to_string()));
            rust.row_clearable = qsl_snap(snapshot.rows.iter().map(|r| r.clearable.to_string()));
            rust.has_pending_changes = snapshot.has_pending_changes;
            rust.yaml_mode = snapshot.yaml_mode;
            rust.yaml_text = QString::from(snapshot.yaml_text.as_str());
            rust.yaml_path = QString::from(snapshot.yaml_path.as_str());
            rust.loading = snapshot.loading;
            rust.saving = snapshot.saving;
            rust.yaml_loading = snapshot.yaml_loading;
            rust.yaml_saving = snapshot.yaml_saving;
            rust.error = QString::from(snapshot.error.as_str());
            rust.error_auth_stale = snapshot.error_auth_stale;
            rust.toast = QString::from(snapshot.toast.as_str());
            rust.refresh_seq = i32::try_from(snapshot.refresh_seq).unwrap_or(i32::MAX);
            rust.last_write_call = QString::from(snapshot.last_write_call.as_str());
            rust.field_types = snapshot
                .rows
                .iter()
                .map(|r| (r.key.clone(), r.field_type.clone()))
                .collect();
        });
        self.as_mut().config_changed();
    }

    pub fn activate(mut self: Pin<&mut Self>, profile_id: &QString) {
        self.as_ref()
            .rust()
            .engine
            .activate(&profile_id.to_string());
        self.as_mut().config_changed();
    }

    pub fn refresh(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.refresh();
        self.as_mut().config_changed();
    }

    pub fn set_field(mut self: Pin<&mut Self>, key: &QString, value_text: &QString) {
        let key = key.to_string();
        let raw = value_text.to_string();
        let field_type = self
            .as_ref()
            .rust()
            .field_types
            .get(&key)
            .and_then(|t| t.clone());
        let value = coerce_input(field_type.as_deref(), &raw);
        self.as_ref().rust().engine.set_field(&key, value);
        self.as_mut().config_changed();
    }

    pub fn reset_field(mut self: Pin<&mut Self>, key: &QString) {
        self.as_ref().rust().engine.reset_field(&key.to_string());
        self.as_mut().config_changed();
    }

    pub fn clear_field(mut self: Pin<&mut Self>, key: &QString) {
        self.as_ref().rust().engine.clear_field(&key.to_string());
        self.as_mut().config_changed();
    }

    pub fn set_active_category(mut self: Pin<&mut Self>, category: &QString) {
        self.as_ref()
            .rust()
            .engine
            .set_active_category(&category.to_string());
        self.as_mut().config_changed();
    }

    pub fn set_search_query(mut self: Pin<&mut Self>, query: &QString) {
        self.as_ref()
            .rust()
            .engine
            .set_search_query(&query.to_string());
        self.as_mut().config_changed();
    }

    pub fn toggle_yaml_mode(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.toggle_yaml_mode();
        self.as_mut().config_changed();
    }

    pub fn set_yaml_text(mut self: Pin<&mut Self>, text: &QString) {
        self.as_ref().rust().engine.set_yaml_text(&text.to_string());
        self.as_mut().config_changed();
    }

    pub fn save_config(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.save_config();
        self.as_mut().config_changed();
    }

    pub fn save_yaml_config(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.save_yaml_config();
        self.as_mut().config_changed();
    }

    pub fn reset_category_to_defaults(mut self: Pin<&mut Self>, category: &QString) {
        self.as_ref()
            .rust()
            .engine
            .reset_category_to_defaults(&category.to_string());
        self.as_mut().config_changed();
    }

    pub fn start_config_fixture(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.start_fixture();
        self.as_mut().config_changed();
    }

    pub fn fixture_set_raw_save_fails(mut self: Pin<&mut Self>, fails: bool) {
        self.as_ref()
            .rust()
            .engine
            .fixture_set_raw_save_fails(fails);
        self.as_mut().config_changed();
    }

    // ── helper (GUI thread only) ─────────────────────────────────────────

    fn rust_set(mut self: Pin<&mut Self>, f: impl FnOnce(&mut ConfigRust)) {
        f(self.as_mut().rust_mut().get_mut());
    }
}

fn qsl_snap(items: impl IntoIterator<Item = String>) -> QStringList {
    items.into_iter().map(QString::from).collect()
}
