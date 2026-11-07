//! E3.10 Plugins bridge — the QObject wiring the plugins engine
//! ([`crate::plugins`]) into QML. Split mirrors config_bridge.rs: ALL logic
//! lives in the Qt-free engine; this file only binds snapshots to Qt
//! properties and forwards GUI commands.
//!
//! The card lists travel as JSON text (`pluginsJson`, `catalogJson`,
//! `detailJson`, …): one property carries a whole card list, and the QML side
//! does `JSON.parse` — a deliberate deviation from the parallel-QStringList
//! shape of the config section (recorded in protocol-notes §"Plugins section").

use core::pin::Pin;
use cxx_qt::CxxQtType;
use cxx_qt_lib::QString;
use std::sync::{Arc, Mutex};

use crate::plugins::{PluginsEngine, PluginsEngineConfig, PluginsSnapshot};

/// The bridge definition for the Plugins QObject.
#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        /// A Qt Core UTF-16 string.
        type QString = cxx_qt_lib::QString;
    }

    extern "RustQt" {
        /// Plugins section state + the engine handle (card E3.10).
        #[qobject]
        #[qml_element]
        #[qproperty(QString, tab, READ, NOTIFY = plugins_changed)]
        /// Installed cards: JSON array of plugin rows (see `plugin_row_json`).
        #[qproperty(QString, plugins_json, cxx_name = "pluginsJson", READ, NOTIFY = plugins_changed)]
        #[qproperty(QString, orphans_json, cxx_name = "orphansJson", READ, NOTIFY = plugins_changed)]
        #[qproperty(QString, providers_json, cxx_name = "providersJson", READ, NOTIFY = plugins_changed)]
        #[qproperty(QString, memory_provider, cxx_name = "memoryProvider", READ, NOTIFY = plugins_changed)]
        #[qproperty(QString, context_engine, cxx_name = "contextEngine", READ, NOTIFY = plugins_changed)]
        #[qproperty(bool, loading, READ, NOTIFY = plugins_changed)]
        #[qproperty(QString, error, READ, NOTIFY = plugins_changed)]
        #[qproperty(
            bool,
            error_auth_stale,
            cxx_name = "errorAuthStale",
            READ,
            NOTIFY = plugins_changed
        )]
        #[qproperty(QString, toast, READ, NOTIFY = plugins_changed)]
        #[qproperty(QString, busy_row, cxx_name = "busyRow", READ, NOTIFY = plugins_changed)]
        #[qproperty(bool, update_all_busy, cxx_name = "updateAllBusy", READ, NOTIFY = plugins_changed)]
        #[qproperty(bool, auto_update_busy, cxx_name = "autoUpdateBusy", READ, NOTIFY = plugins_changed)]
        #[qproperty(bool, auto_apply, cxx_name = "autoApply", READ, NOTIFY = plugins_changed)]
        #[qproperty(i32, check_hours, cxx_name = "checkHours", READ, NOTIFY = plugins_changed)]
        #[qproperty(bool, install_busy, cxx_name = "installBusy", READ, NOTIFY = plugins_changed)]
        #[qproperty(i32, install_done_seq, cxx_name = "installDoneSeq", READ, NOTIFY = plugins_changed)]
        #[qproperty(bool, providers_busy, cxx_name = "providersBusy", READ, NOTIFY = plugins_changed)]
        #[qproperty(bool, rescan_busy, cxx_name = "rescanBusy", READ, NOTIFY = plugins_changed)]
        #[qproperty(QString, catalog_json, cxx_name = "catalogJson", READ, NOTIFY = plugins_changed)]
        #[qproperty(bool, catalog_loading, cxx_name = "catalogLoading", READ, NOTIFY = plugins_changed)]
        #[qproperty(QString, catalog_error, cxx_name = "catalogError", READ, NOTIFY = plugins_changed)]
        #[qproperty(
            QString,
            catalog_installing,
            cxx_name = "catalogInstalling",
            READ,
            NOTIFY = plugins_changed
        )]
        #[qproperty(QString, catalog_query, cxx_name = "catalogQuery", READ, NOTIFY = plugins_changed)]
        #[qproperty(QString, catalog_tier, cxx_name = "catalogTier", READ, NOTIFY = plugins_changed)]
        #[qproperty(QString, remove_confirm, cxx_name = "removeConfirm", READ, NOTIFY = plugins_changed)]
        #[qproperty(QString, consent_json, cxx_name = "consentJson", READ, NOTIFY = plugins_changed)]
        #[qproperty(QString, detail_json, cxx_name = "detailJson", READ, NOTIFY = plugins_changed)]
        #[qproperty(i32, refresh_seq, cxx_name = "refreshSeq", READ, NOTIFY = plugins_changed)]
        type Plugins = super::PluginsRust;

        /// Shared property-change notification for every property above.
        #[qsignal]
        #[cxx_name = "pluginsChanged"]
        fn plugins_changed(self: Pin<&mut Self>);

        /// Drain the engine's newest snapshot onto the properties (GUI timer).
        #[qinvokable]
        #[cxx_name = "pumpPlugins"]
        fn pump_plugins(self: Pin<&mut Self>);

        /// Attach to a saved connection profile (empty = the selected one).
        #[qinvokable]
        #[cxx_name = "activate"]
        fn activate(self: Pin<&mut Self>, profile_id: &QString);

        #[qinvokable]
        #[cxx_name = "refresh"]
        fn refresh(self: Pin<&mut Self>);

        #[qinvokable]
        #[cxx_name = "rescan"]
        fn rescan(self: Pin<&mut Self>);

        /// Card #1783: unattended update of every plugin the backend plan moves.
        #[qinvokable]
        #[cxx_name = "updateAll"]
        fn update_all(self: Pin<&mut Self>);

        /// Card #1783: the profile's auto-update switch (`plugins.auto_apply`).
        #[qinvokable]
        #[cxx_name = "setAutoUpdate"]
        fn set_auto_update(self: Pin<&mut Self>, enable: bool);

        #[qinvokable]
        #[cxx_name = "setTab"]
        fn set_tab(self: Pin<&mut Self>, tab: &QString);

        #[qinvokable]
        #[cxx_name = "loadCatalog"]
        fn load_catalog(self: Pin<&mut Self>);

        #[qinvokable]
        #[cxx_name = "setCatalogQuery"]
        fn set_catalog_query(self: Pin<&mut Self>, query: &QString);

        /// Empty tier = all; otherwise `official` / `community` / any tier text.
        #[qinvokable]
        #[cxx_name = "setCatalogTier"]
        fn set_catalog_tier(self: Pin<&mut Self>, tier: &QString);

        #[qinvokable]
        #[cxx_name = "toggle"]
        fn toggle(self: Pin<&mut Self>, name: &QString, enable: bool);

        #[qinvokable]
        #[cxx_name = "setVisibility"]
        fn set_visibility(self: Pin<&mut Self>, name: &QString);

        #[qinvokable]
        #[cxx_name = "installIdentifier"]
        fn install_identifier(
            self: Pin<&mut Self>,
            identifier: &QString,
            force: bool,
            enable: bool,
        );

        #[qinvokable]
        #[cxx_name = "installCatalog"]
        fn install_catalog(self: Pin<&mut Self>, name: &QString, force: bool);

        #[qinvokable]
        #[cxx_name = "update"]
        fn update(self: Pin<&mut Self>, name: &QString);

        #[qinvokable]
        #[cxx_name = "confirmUpdate"]
        fn confirm_update(self: Pin<&mut Self>);

        #[qinvokable]
        #[cxx_name = "cancelUpdate"]
        fn cancel_update(self: Pin<&mut Self>);

        #[qinvokable]
        #[cxx_name = "requestRemove"]
        fn request_remove(self: Pin<&mut Self>, name: &QString);

        #[qinvokable]
        #[cxx_name = "confirmRemove"]
        fn confirm_remove(self: Pin<&mut Self>);

        #[qinvokable]
        #[cxx_name = "cancelRemove"]
        fn cancel_remove(self: Pin<&mut Self>);

        /// Empty name = the builtin sentinel (config defaults).
        #[qinvokable]
        #[cxx_name = "setMemoryProvider"]
        fn set_memory_provider(self: Pin<&mut Self>, name: &QString);

        #[qinvokable]
        #[cxx_name = "setContextEngine"]
        fn set_context_engine(self: Pin<&mut Self>, name: &QString);

        #[qinvokable]
        #[cxx_name = "saveProviders"]
        fn save_providers(self: Pin<&mut Self>);

        #[qinvokable]
        #[cxx_name = "openDetail"]
        fn open_detail(self: Pin<&mut Self>, name: &QString);

        #[qinvokable]
        #[cxx_name = "closeDetail"]
        fn close_detail(self: Pin<&mut Self>);

        #[qinvokable]
        #[cxx_name = "setDetailEdit"]
        fn set_detail_edit(self: Pin<&mut Self>, key: &QString, value: &QString);

        #[qinvokable]
        #[cxx_name = "saveSettings"]
        fn save_settings(self: Pin<&mut Self>);
    }
}

/// Rust state behind the `Plugins` QObject. Property fields ARE the storage.
pub struct PluginsRust {
    tab: QString,
    plugins_json: QString,
    orphans_json: QString,
    providers_json: QString,
    memory_provider: QString,
    context_engine: QString,
    loading: bool,
    error: QString,
    error_auth_stale: bool,
    toast: QString,
    busy_row: QString,
    update_all_busy: bool,
    auto_update_busy: bool,
    auto_apply: bool,
    check_hours: i32,
    install_busy: bool,
    install_done_seq: i32,
    providers_busy: bool,
    rescan_busy: bool,
    catalog_json: QString,
    catalog_loading: bool,
    catalog_error: QString,
    catalog_installing: QString,
    catalog_query: QString,
    catalog_tier: QString,
    remove_confirm: QString,
    consent_json: QString,
    detail_json: QString,
    refresh_seq: i32,
    /// Owned plugins engine (tokio sidecar + mpsc snapshot endpoint).
    engine: PluginsEngine,
    /// Snapshot channel drained by `pump_plugins` on the GUI thread.
    engine_rx: Arc<Mutex<std::sync::mpsc::Receiver<PluginsSnapshot>>>,
}

impl Default for PluginsRust {
    fn default() -> Self {
        let engine = PluginsEngine::with_config(PluginsEngineConfig::default());
        let engine_rx = engine.receiver();
        Self {
            tab: QString::from("installed"),
            plugins_json: QString::from("[]"),
            orphans_json: QString::from("[]"),
            providers_json: QString::from("{}"),
            memory_provider: QString::default(),
            context_engine: QString::from("compressor"),
            loading: false,
            error: QString::default(),
            error_auth_stale: false,
            toast: QString::default(),
            busy_row: QString::default(),
            update_all_busy: false,
            auto_update_busy: false,
            auto_apply: false,
            check_hours: 24,
            install_busy: false,
            install_done_seq: 0,
            providers_busy: false,
            rescan_busy: false,
            catalog_json: QString::from("[]"),
            catalog_loading: false,
            catalog_error: QString::default(),
            catalog_installing: QString::default(),
            catalog_query: QString::default(),
            catalog_tier: QString::default(),
            remove_confirm: QString::default(),
            consent_json: QString::default(),
            detail_json: QString::default(),
            refresh_seq: 0,
            engine,
            engine_rx,
        }
    }
}

impl qobject::Plugins {
    pub fn pump_plugins(mut self: Pin<&mut Self>) {
        let newest = {
            let rx = self.as_ref().rust().engine_rx.clone();
            let guard = rx.lock().expect("plugins engine receiver mutex poisoned");
            let mut last: Option<PluginsSnapshot> = None;
            while let Ok(snapshot) = guard.try_recv() {
                last = Some(snapshot);
            }
            last
        };
        let Some(snapshot) = newest else {
            return;
        };
        self.as_mut().rust_set(|rust| {
            rust.tab = QString::from(snapshot.tab.as_str());
            rust.plugins_json = QString::from(snapshot.plugins_json.as_str());
            rust.orphans_json = QString::from(snapshot.orphans_json.as_str());
            rust.providers_json = QString::from(snapshot.providers_json.as_str());
            rust.memory_provider = QString::from(snapshot.memory_provider.as_str());
            rust.context_engine = QString::from(snapshot.context_engine.as_str());
            rust.loading = snapshot.loading;
            rust.error = QString::from(snapshot.error.as_str());
            rust.error_auth_stale = snapshot.error_auth_stale;
            rust.toast = QString::from(snapshot.toast.as_str());
            rust.busy_row = QString::from(snapshot.busy_row.as_str());
            rust.update_all_busy = snapshot.update_all_busy;
            rust.auto_update_busy = snapshot.auto_update_busy;
            rust.auto_apply = snapshot.auto_apply;
            rust.check_hours = i32::try_from(snapshot.check_hours).unwrap_or(24);
            rust.install_busy = snapshot.install_busy;
            rust.install_done_seq = i32::try_from(snapshot.install_done_seq).unwrap_or(i32::MAX);
            rust.providers_busy = snapshot.providers_busy;
            rust.rescan_busy = snapshot.rescan_busy;
            rust.catalog_json = QString::from(snapshot.catalog_json.as_str());
            rust.catalog_loading = snapshot.catalog_loading;
            rust.catalog_error = QString::from(snapshot.catalog_error.as_str());
            rust.catalog_installing = QString::from(snapshot.catalog_installing.as_str());
            rust.catalog_query = QString::from(snapshot.catalog_query.as_str());
            rust.catalog_tier = QString::from(snapshot.catalog_tier.as_str());
            rust.remove_confirm = QString::from(snapshot.remove_confirm.as_str());
            rust.consent_json = QString::from(snapshot.consent_json.as_str());
            rust.detail_json = QString::from(snapshot.detail_json.as_str());
            rust.refresh_seq = i32::try_from(snapshot.refresh_seq).unwrap_or(i32::MAX);
        });
        self.as_mut().plugins_changed();
    }

    pub fn activate(self: Pin<&mut Self>, profile_id: &QString) {
        self.as_ref()
            .rust()
            .engine
            .activate(&profile_id.to_string());
    }

    pub fn refresh(self: Pin<&mut Self>) {
        self.as_ref().rust().engine.refresh();
    }

    pub fn rescan(self: Pin<&mut Self>) {
        self.as_ref().rust().engine.rescan();
    }

    pub fn update_all(self: Pin<&mut Self>) {
        self.as_ref().rust().engine.update_all();
    }

    pub fn set_auto_update(self: Pin<&mut Self>, enable: bool) {
        self.as_ref().rust().engine.set_auto_update(enable);
    }

    pub fn set_tab(self: Pin<&mut Self>, tab: &QString) {
        self.as_ref().rust().engine.set_tab(&tab.to_string());
    }

    pub fn load_catalog(self: Pin<&mut Self>) {
        self.as_ref().rust().engine.load_catalog();
    }

    pub fn set_catalog_query(self: Pin<&mut Self>, query: &QString) {
        self.as_ref()
            .rust()
            .engine
            .set_catalog_query(&query.to_string());
    }

    pub fn set_catalog_tier(self: Pin<&mut Self>, tier: &QString) {
        self.as_ref()
            .rust()
            .engine
            .set_catalog_tier(&tier.to_string());
    }

    pub fn toggle(self: Pin<&mut Self>, name: &QString, enable: bool) {
        self.as_ref()
            .rust()
            .engine
            .toggle(&name.to_string(), enable);
    }

    pub fn set_visibility(self: Pin<&mut Self>, name: &QString) {
        self.as_ref()
            .rust()
            .engine
            .set_visibility(&name.to_string());
    }

    pub fn install_identifier(
        self: Pin<&mut Self>,
        identifier: &QString,
        force: bool,
        enable: bool,
    ) {
        self.as_ref()
            .rust()
            .engine
            .install_identifier(&identifier.to_string(), force, enable);
    }

    pub fn install_catalog(self: Pin<&mut Self>, name: &QString, force: bool) {
        self.as_ref()
            .rust()
            .engine
            .install_catalog(&name.to_string(), force);
    }

    pub fn update(self: Pin<&mut Self>, name: &QString) {
        self.as_ref().rust().engine.update(&name.to_string());
    }

    pub fn confirm_update(self: Pin<&mut Self>) {
        self.as_ref().rust().engine.confirm_update();
    }

    pub fn cancel_update(self: Pin<&mut Self>) {
        self.as_ref().rust().engine.cancel_update();
    }

    pub fn request_remove(self: Pin<&mut Self>, name: &QString) {
        self.as_ref()
            .rust()
            .engine
            .request_remove(&name.to_string());
    }

    pub fn confirm_remove(self: Pin<&mut Self>) {
        self.as_ref().rust().engine.confirm_remove();
    }

    pub fn cancel_remove(self: Pin<&mut Self>) {
        self.as_ref().rust().engine.cancel_remove();
    }

    pub fn set_memory_provider(self: Pin<&mut Self>, name: &QString) {
        self.as_ref()
            .rust()
            .engine
            .set_memory_provider(&name.to_string());
    }

    pub fn set_context_engine(self: Pin<&mut Self>, name: &QString) {
        self.as_ref()
            .rust()
            .engine
            .set_context_engine(&name.to_string());
    }

    pub fn save_providers(self: Pin<&mut Self>) {
        self.as_ref().rust().engine.save_providers();
    }

    pub fn open_detail(self: Pin<&mut Self>, name: &QString) {
        self.as_ref().rust().engine.open_detail(&name.to_string());
    }

    pub fn close_detail(self: Pin<&mut Self>) {
        self.as_ref().rust().engine.close_detail();
    }

    pub fn set_detail_edit(self: Pin<&mut Self>, key: &QString, value: &QString) {
        self.as_ref()
            .rust()
            .engine
            .set_detail_edit(&key.to_string(), &value.to_string());
    }

    pub fn save_settings(self: Pin<&mut Self>) {
        self.as_ref().rust().engine.save_settings();
    }

    // ── helper (GUI thread only) ─────────────────────────────────────────

    fn rust_set(mut self: Pin<&mut Self>, f: impl FnOnce(&mut PluginsRust)) {
        f(self.as_mut().rust_mut().get_mut());
    }
}
