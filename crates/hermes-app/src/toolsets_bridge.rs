//! E3.7 Toolsets bridge — the QObject wiring the toolsets engine into QML.
//! Split mirrors config_bridge.rs: ALL logic lives in the Qt-free engine
//! ([`crate::toolsets`]); this file only binds engine snapshots to Qt
//! properties and forwards GUI-side commands.
//!
//! Rows render from ONE QStringList per view, each entry a JSON object of
//! the engine's row view (`listRows` = toolsets, `providerRows` = provider
//! cards with their env-var rows nested). That is a desktop delta from the
//! config section's parallel-array precedent: provider → env-var is a
//! two-level tree that parallel arrays cannot carry without QML-side joins
//! (protocol-notes, E3.7). QML `JSON.parse`s the entries; it computes nothing.

use core::pin::Pin;
use cxx_qt::CxxQtType;
use cxx_qt_lib::{QString, QStringList};
use std::sync::{Arc, Mutex};

use crate::toolsets::{ToolsetsEngine, ToolsetsEngineConfig, ToolsetsSnapshot};

/// The bridge definition for the toolsets QObject.
#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        /// A Qt Core UTF-16 string.
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qstringlist.h");
        /// A Qt Core list of strings (JSON rows into QML).
        type QStringList = cxx_qt_lib::QStringList;
    }

    extern "RustQt" {
        /// Toolsets section state + the engine handle (card E3.7).
        #[qobject]
        #[qml_element]
        // ── list page ──
        #[qproperty(QStringList, list_rows, cxx_name = "listRows", READ, NOTIFY = toolsets_changed)]
        #[qproperty(QString, search_query, cxx_name = "searchQuery", READ, NOTIFY = toolsets_changed)]
        #[qproperty(QString, status_filter, cxx_name = "statusFilter", READ, NOTIFY = toolsets_changed)]
        #[qproperty(bool, list_loading, cxx_name = "listLoading", READ, NOTIFY = toolsets_changed)]
        #[qproperty(QString, list_error, cxx_name = "listError", READ, NOTIFY = toolsets_changed)]
        // ── detail page ──
        #[qproperty(QString, detail_name, cxx_name = "detailName", READ, NOTIFY = toolsets_changed)]
        #[qproperty(QString, detail_title, cxx_name = "detailTitle", READ, NOTIFY = toolsets_changed)]
        #[qproperty(bool, detail_loading, cxx_name = "detailLoading", READ, NOTIFY = toolsets_changed)]
        #[qproperty(QString, detail_error, cxx_name = "detailError", READ, NOTIFY = toolsets_changed)]
        #[qproperty(QString, active_search_backend, cxx_name = "activeSearchBackend", READ, NOTIFY = toolsets_changed)]
        #[qproperty(QString, active_extract_backend, cxx_name = "activeExtractBackend", READ, NOTIFY = toolsets_changed)]
        #[qproperty(bool, has_category, cxx_name = "hasCategory", READ, NOTIFY = toolsets_changed)]
        #[qproperty(QStringList, provider_rows, cxx_name = "providerRows", READ, NOTIFY = toolsets_changed)]
        #[qproperty(QString, pending_delete_key, cxx_name = "pendingDeleteKey", READ, NOTIFY = toolsets_changed)]
        // ── toast/error surface ──
        #[qproperty(QString, toast, READ, NOTIFY = toolsets_changed)]
        #[qproperty(bool, error_auth_stale, cxx_name = "errorAuthStale", READ, NOTIFY = toolsets_changed)]
        // ── completed GET fetches + the last write call (smoke proof) ──
        #[qproperty(i32, refresh_seq, cxx_name = "refreshSeq", READ, NOTIFY = toolsets_changed)]
        #[qproperty(QString, last_write_call, cxx_name = "lastWriteCall", READ, NOTIFY = toolsets_changed)]
        #[qproperty(QString, last_write_body, cxx_name = "lastWriteBody", READ, NOTIFY = toolsets_changed)]
        type Toolsets = super::ToolsetsRust;

        /// Shared property-change notification for every property above.
        #[qsignal]
        #[cxx_name = "toolsetsChanged"]
        fn toolsets_changed(self: Pin<&mut Self>);

        /// Snapshot pump (the page's 33 ms Timer calls it; all Qt mutations
        /// stay on the GUI thread).
        #[qinvokable]
        #[cxx_name = "pumpToolsets"]
        fn pump_toolsets(self: Pin<&mut Self>);

        /// Attach to a saved profile (empty id = the selected profile).
        #[qinvokable]
        #[cxx_name = "activate"]
        fn activate(self: Pin<&mut Self>, profile_id: &QString);

        /// Fresh list load (screen visit / explicit retry).
        #[qinvokable]
        #[cxx_name = "refresh"]
        fn refresh(self: Pin<&mut Self>);

        #[qinvokable]
        #[cxx_name = "setSearchQuery"]
        fn set_search_query(self: Pin<&mut Self>, query: &QString);

        /// "all" | "enabled" | "disabled" (mobile StatusFilter).
        #[qinvokable]
        #[cxx_name = "setStatusFilter"]
        fn set_status_filter(self: Pin<&mut Self>, filter: &QString);

        /// Optimistic enable/disable toggle for one toolset.
        #[qinvokable]
        #[cxx_name = "toggle"]
        fn toggle(self: Pin<&mut Self>, name: &QString);

        /// Drill into a toolset (the detail page opens on `detailName`).
        #[qinvokable]
        #[cxx_name = "openDetail"]
        fn open_detail(self: Pin<&mut Self>, name: &QString);

        /// Back to the list.
        #[qinvokable]
        #[cxx_name = "closeDetail"]
        fn close_detail(self: Pin<&mut Self>);

        #[qinvokable]
        #[cxx_name = "refreshDetail"]
        fn refresh_detail(self: Pin<&mut Self>);

        #[qinvokable]
        #[cxx_name = "toggleProviderExpanded"]
        fn toggle_provider_expanded(self: Pin<&mut Self>, provider: &QString);

        #[qinvokable]
        #[cxx_name = "selectProvider"]
        fn select_provider(self: Pin<&mut Self>, provider: &QString);

        /// Save one env value (blank = no request, mobile parity).
        #[qinvokable]
        #[cxx_name = "saveEnv"]
        fn save_env(self: Pin<&mut Self>, key: &QString, value: &QString);

        /// Opens the destructive confirm for one env key (nothing sent).
        #[qinvokable]
        #[cxx_name = "requestDeleteEnv"]
        fn request_delete_env(self: Pin<&mut Self>, key: &QString);

        #[qinvokable]
        #[cxx_name = "cancelDeleteEnv"]
        fn cancel_delete_env(self: Pin<&mut Self>);

        #[qinvokable]
        #[cxx_name = "confirmDeleteEnv"]
        fn confirm_delete_env(self: Pin<&mut Self>);

        #[qinvokable]
        #[cxx_name = "revealEnv"]
        fn reveal_env(self: Pin<&mut Self>, key: &QString);

        #[qinvokable]
        #[cxx_name = "hideEnv"]
        fn hide_env(self: Pin<&mut Self>, key: &QString);

        /// Spawn a provider's post-setup install and tail its status.
        #[qinvokable]
        #[cxx_name = "runPostSetup"]
        fn run_post_setup(self: Pin<&mut Self>, key: &QString);

        #[qinvokable]
        #[cxx_name = "closePostSetup"]
        fn close_post_setup(self: Pin<&mut Self>);

        /// --settingssmoke only: canned in-memory fixture, no sockets.
        #[qinvokable]
        #[cxx_name = "startToolsetsFixture"]
        fn start_toolsets_fixture(self: Pin<&mut Self>);
    }
}

/// Rust state behind the `Toolsets` QObject. Property fields ARE the storage.
pub struct ToolsetsRust {
    list_rows: QStringList,
    search_query: QString,
    status_filter: QString,
    list_loading: bool,
    list_error: QString,
    detail_name: QString,
    detail_title: QString,
    detail_loading: bool,
    detail_error: QString,
    active_search_backend: QString,
    active_extract_backend: QString,
    has_category: bool,
    provider_rows: QStringList,
    pending_delete_key: QString,
    toast: QString,
    error_auth_stale: bool,
    refresh_seq: i32,
    last_write_call: QString,
    last_write_body: QString,
    /// Owned toolsets engine (tokio sidecar + mpsc snapshot endpoint).
    engine: ToolsetsEngine,
    /// Snapshot channel drained by `pump_toolsets` on the GUI thread.
    engine_rx: Arc<Mutex<std::sync::mpsc::Receiver<ToolsetsSnapshot>>>,
}

impl Default for ToolsetsRust {
    fn default() -> Self {
        let engine = ToolsetsEngine::with_config(ToolsetsEngineConfig::default());
        let engine_rx = engine.receiver();
        Self {
            list_rows: QStringList::default(),
            search_query: QString::default(),
            status_filter: QString::from("all"),
            list_loading: false,
            list_error: QString::default(),
            detail_name: QString::default(),
            detail_title: QString::default(),
            detail_loading: false,
            detail_error: QString::default(),
            active_search_backend: QString::default(),
            active_extract_backend: QString::default(),
            has_category: false,
            provider_rows: QStringList::default(),
            pending_delete_key: QString::default(),
            toast: QString::default(),
            error_auth_stale: false,
            refresh_seq: 0,
            last_write_call: QString::default(),
            last_write_body: QString::default(),
            engine,
            engine_rx,
        }
    }
}

impl qobject::Toolsets {
    // ── invokables ───────────────────────────────────────────────────────

    pub fn pump_toolsets(mut self: Pin<&mut Self>) {
        let newest = {
            let rx = self.as_ref().rust().engine_rx.clone();
            let guard = rx.lock().expect("toolsets engine receiver mutex poisoned");
            let mut last: Option<ToolsetsSnapshot> = None;
            while let Ok(snapshot) = guard.try_recv() {
                last = Some(snapshot);
            }
            last
        };
        let Some(snapshot) = newest else {
            return;
        };
        self.as_mut().rust_set(|rust| {
            rust.list_rows = qsl_json(&snapshot.list_rows);
            rust.search_query = QString::from(snapshot.search_query.as_str());
            rust.status_filter = QString::from(snapshot.status_filter.as_str());
            rust.list_loading = snapshot.list_loading;
            rust.list_error = QString::from(snapshot.list_error.as_str());
            rust.detail_name = QString::from(snapshot.detail_name.as_str());
            rust.detail_title = QString::from(snapshot.detail_title.as_str());
            rust.detail_loading = snapshot.detail_loading;
            rust.detail_error = QString::from(snapshot.detail_error.as_str());
            rust.active_search_backend = QString::from(snapshot.active_search_backend.as_str());
            rust.active_extract_backend = QString::from(snapshot.active_extract_backend.as_str());
            rust.has_category = snapshot.has_category;
            rust.provider_rows = qsl_json(&snapshot.providers);
            rust.pending_delete_key = QString::from(snapshot.pending_delete_key.as_str());
            rust.toast = QString::from(snapshot.toast.as_str());
            rust.error_auth_stale = snapshot.error_auth_stale;
            rust.refresh_seq = i32::try_from(snapshot.refresh_seq).unwrap_or(i32::MAX);
            rust.last_write_call = QString::from(snapshot.last_write_call.as_str());
            rust.last_write_body = QString::from(snapshot.last_write_body.as_str());
        });
        self.as_mut().toolsets_changed();
    }

    pub fn activate(mut self: Pin<&mut Self>, profile_id: &QString) {
        self.as_ref()
            .rust()
            .engine
            .activate(&profile_id.to_string());
        self.as_mut().toolsets_changed();
    }

    pub fn refresh(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.refresh();
        self.as_mut().toolsets_changed();
    }

    pub fn set_search_query(mut self: Pin<&mut Self>, query: &QString) {
        self.as_ref()
            .rust()
            .engine
            .set_search_query(&query.to_string());
        self.as_mut().toolsets_changed();
    }

    pub fn set_status_filter(mut self: Pin<&mut Self>, filter: &QString) {
        self.as_ref()
            .rust()
            .engine
            .set_status_filter(&filter.to_string());
        self.as_mut().toolsets_changed();
    }

    pub fn toggle(mut self: Pin<&mut Self>, name: &QString) {
        self.as_ref().rust().engine.toggle(&name.to_string());
        self.as_mut().toolsets_changed();
    }

    pub fn open_detail(mut self: Pin<&mut Self>, name: &QString) {
        self.as_ref().rust().engine.open_detail(&name.to_string());
        self.as_mut().toolsets_changed();
    }

    pub fn close_detail(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.close_detail();
        self.as_mut().toolsets_changed();
    }

    pub fn refresh_detail(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.refresh_detail();
        self.as_mut().toolsets_changed();
    }

    pub fn toggle_provider_expanded(mut self: Pin<&mut Self>, provider: &QString) {
        self.as_ref()
            .rust()
            .engine
            .toggle_provider_expanded(&provider.to_string());
        self.as_mut().toolsets_changed();
    }

    pub fn select_provider(mut self: Pin<&mut Self>, provider: &QString) {
        self.as_ref()
            .rust()
            .engine
            .select_provider(&provider.to_string());
        self.as_mut().toolsets_changed();
    }

    pub fn save_env(mut self: Pin<&mut Self>, key: &QString, value: &QString) {
        // The value is a secret: it goes straight to the engine, never logged.
        self.as_ref()
            .rust()
            .engine
            .save_env(&key.to_string(), &value.to_string());
        self.as_mut().toolsets_changed();
    }

    pub fn request_delete_env(mut self: Pin<&mut Self>, key: &QString) {
        self.as_ref()
            .rust()
            .engine
            .request_delete_env(&key.to_string());
        self.as_mut().toolsets_changed();
    }

    pub fn cancel_delete_env(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.cancel_delete_env();
        self.as_mut().toolsets_changed();
    }

    pub fn confirm_delete_env(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.confirm_delete_env();
        self.as_mut().toolsets_changed();
    }

    pub fn reveal_env(mut self: Pin<&mut Self>, key: &QString) {
        self.as_ref().rust().engine.reveal_env(&key.to_string());
        self.as_mut().toolsets_changed();
    }

    pub fn hide_env(mut self: Pin<&mut Self>, key: &QString) {
        self.as_ref().rust().engine.hide_env(&key.to_string());
        self.as_mut().toolsets_changed();
    }

    pub fn run_post_setup(mut self: Pin<&mut Self>, key: &QString) {
        self.as_ref().rust().engine.run_post_setup(&key.to_string());
        self.as_mut().toolsets_changed();
    }

    pub fn close_post_setup(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.close_post_setup();
        self.as_mut().toolsets_changed();
    }

    pub fn start_toolsets_fixture(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.start_fixture();
        self.as_mut().toolsets_changed();
    }

    // ── helper (GUI thread only) ─────────────────────────────────────────

    fn rust_set(mut self: Pin<&mut Self>, f: impl FnOnce(&mut ToolsetsRust)) {
        f(self.as_mut().rust_mut().get_mut());
    }
}

/// One JSON string per view row (QML `JSON.parse`s it). Serializing a plain
/// row view cannot fail; a failure degrades to an empty entry, never a panic.
fn qsl_json<T: serde::Serialize>(items: &[T]) -> QStringList {
    items
        .iter()
        .map(|item| QString::from(serde_json::to_string(item).unwrap_or_default().as_str()))
        .collect()
}
