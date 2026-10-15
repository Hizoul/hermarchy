//! E3.5 Keys bridge — the QObject wiring the keys engine into QML.
//! Split mirrors `config_bridge.rs` (E3.4): ALL logic lives in the Qt-free
//! engine ([`crate::keys`]); this file only binds engine snapshots to Qt
//! properties and forwards GUI-side commands.
//!
//! Rows render from card-locked PARALLEL QStringList properties (cxx-qt 0.10
//! has no list-model surface); bool cells ride as `"true"`/`"false"`
//! strings (`config_bridge.rs` / `cron_bridge.rs` precedent). The QML type
//! is `EnvKeys` (id `envKeys`) — not `Keys`, which collides with QtQuick's
//! `Keys` attached property.
//!
//! Secret rule: a revealed value rides `rowValues` to the GUI only (display
//! and the copy affordance); nothing here logs it.

use core::pin::Pin;
use cxx_qt::CxxQtType;
use cxx_qt_lib::{QString, QStringList};
use std::sync::{Arc, Mutex};

use crate::keys::{KeysEngine, KeysEngineConfig, KeysSnapshot, status_label};

/// The bridge definition for the keys QObject.
#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        /// A Qt Core UTF-16 string.
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qstringlist.h");
        /// A Qt Core list of strings (env rows into QML).
        type QStringList = cxx_qt_lib::QStringList;
    }

    extern "RustQt" {
        /// Keys section state + the engine handle (card E3.5).
        #[qobject]
        #[qml_element]
        // ── category chips (`activeCategory` "" = All) ──
        #[qproperty(QStringList, categories, READ, NOTIFY = keys_state_changed)]
        #[qproperty(
            QStringList,
            category_counts,
            cxx_name = "categoryCounts",
            READ,
            NOTIFY = keys_state_changed
        )]
        #[qproperty(i32, total_count, cxx_name = "totalCount", READ, NOTIFY = keys_state_changed)]
        #[qproperty(
            QString,
            active_category,
            cxx_name = "activeCategory",
            READ,
            NOTIFY = keys_state_changed
        )]
        #[qproperty(QString, search_query, cxx_name = "searchQuery", READ, NOTIFY = keys_state_changed)]
        // ── the filtered row view: parallel arrays ──
        #[qproperty(QStringList, row_keys, cxx_name = "rowKeys", READ, NOTIFY = keys_state_changed)]
        #[qproperty(
            QStringList,
            row_headers,
            cxx_name = "rowHeaders",
            READ,
            NOTIFY = keys_state_changed
        )]
        #[qproperty(
            QStringList,
            row_categories,
            cxx_name = "rowCategories",
            READ,
            NOTIFY = keys_state_changed
        )]
        #[qproperty(
            QStringList,
            row_descriptions,
            cxx_name = "rowDescriptions",
            READ,
            NOTIFY = keys_state_changed
        )]
        #[qproperty(QStringList, row_urls, cxx_name = "rowUrls", READ, NOTIFY = keys_state_changed)]
        #[qproperty(QStringList, row_values, cxx_name = "rowValues", READ, NOTIFY = keys_state_changed)]
        #[qproperty(QStringList, row_status, cxx_name = "rowStatus", READ, NOTIFY = keys_state_changed)]
        #[qproperty(QStringList, row_is_set, cxx_name = "rowIsSet", READ, NOTIFY = keys_state_changed)]
        #[qproperty(
            QStringList,
            row_revealed,
            cxx_name = "rowRevealed",
            READ,
            NOTIFY = keys_state_changed
        )]
        #[qproperty(
            QStringList,
            row_deleting,
            cxx_name = "rowDeleting",
            READ,
            NOTIFY = keys_state_changed
        )]
        // ── loading / error / toast surface ──
        #[qproperty(bool, loading, READ, NOTIFY = keys_state_changed)]
        #[qproperty(QString, error, READ, NOTIFY = keys_state_changed)]
        #[qproperty(
            bool,
            error_auth_stale,
            cxx_name = "errorAuthStale",
            READ,
            NOTIFY = keys_state_changed
        )]
        #[qproperty(QString, toast, READ, NOTIFY = keys_state_changed)]
        // ── restart prompt + confirm gate ──
        #[qproperty(bool, keys_changed, cxx_name = "keysChanged", READ, NOTIFY = keys_state_changed)]
        #[qproperty(bool, restarting, READ, NOTIFY = keys_state_changed)]
        #[qproperty(
            bool,
            restart_confirm_open,
            cxx_name = "restartConfirmOpen",
            READ,
            NOTIFY = keys_state_changed
        )]
        // ── delete confirm gate + add dialog ──
        #[qproperty(QString, delete_target, cxx_name = "deleteTarget", READ, NOTIFY = keys_state_changed)]
        #[qproperty(bool, add_open, cxx_name = "addOpen", READ, NOTIFY = keys_state_changed)]
        #[qproperty(bool, adding, READ, NOTIFY = keys_state_changed)]
        // ── completed GET fetches + the last write call (smoke proof) ──
        #[qproperty(i32, refresh_seq, cxx_name = "refreshSeq", READ, NOTIFY = keys_state_changed)]
        #[qproperty(QString, last_call, cxx_name = "lastCall", READ, NOTIFY = keys_state_changed)]
        type EnvKeys = super::KeysRust;

        /// Shared property-change notification for every property above.
        #[qsignal]
        #[cxx_name = "keysStateChanged"]
        fn keys_state_changed(self: Pin<&mut Self>);

        /// Snapshot pump: drains engine snapshots onto the properties (the
        /// shell's 33 ms Timer calls it; all Qt mutations stay on the GUI
        /// thread).
        #[qinvokable]
        #[cxx_name = "pumpKeys"]
        fn pump_keys(self: Pin<&mut Self>);

        /// Attach to a saved connection profile (empty id = the selected
        /// profile; secrets never cross this boundary).
        #[qinvokable]
        #[cxx_name = "activate"]
        fn activate(self: Pin<&mut Self>, profile_id: &QString);

        /// Fresh list (screen visit / manual refresh / retry).
        #[qinvokable]
        #[cxx_name = "refresh"]
        fn refresh(self: Pin<&mut Self>);

        /// Select a category chip (`""` = All).
        #[qinvokable]
        #[cxx_name = "setActiveCategory"]
        fn set_active_category(self: Pin<&mut Self>, category: &QString);

        /// Set the search filter (key name or description).
        #[qinvokable]
        #[cxx_name = "setSearchQuery"]
        fn set_search_query(self: Pin<&mut Self>, query: &QString);

        /// Open the add dialog.
        #[qinvokable]
        #[cxx_name = "openAdd"]
        fn open_add(self: Pin<&mut Self>);

        /// Close the add dialog (ignored while an add is in flight).
        #[qinvokable]
        #[cxx_name = "dismissAdd"]
        fn dismiss_add(self: Pin<&mut Self>);

        /// Add dialog submit: trimmed; blank → toast, no request.
        #[qinvokable]
        #[cxx_name = "addKey"]
        fn add_key(self: Pin<&mut Self>, name: &QString, value: &QString);

        /// Inline edit save: PUT the typed value.
        #[qinvokable]
        #[cxx_name = "updateKey"]
        fn update_key(self: Pin<&mut Self>, key: &QString, value: &QString);

        /// Delete button: opens the engine-owned confirm gate.
        #[qinvokable]
        #[cxx_name = "requestDelete"]
        fn request_delete(self: Pin<&mut Self>, key: &QString);

        /// Cancel the delete confirm.
        #[qinvokable]
        #[cxx_name = "dismissDelete"]
        fn dismiss_delete(self: Pin<&mut Self>);

        /// Confirm the delete (DELETE api/env).
        #[qinvokable]
        #[cxx_name = "confirmDelete"]
        fn confirm_delete(self: Pin<&mut Self>);

        /// Eye affordance: fetch the live value for one set key.
        #[qinvokable]
        #[cxx_name = "reveal"]
        fn reveal(self: Pin<&mut Self>, key: &QString);

        /// Eye affordance off: drop the held value.
        #[qinvokable]
        #[cxx_name = "hide"]
        fn hide(self: Pin<&mut Self>, key: &QString);

        /// Copy affordance succeeded (toast copy).
        #[qinvokable]
        #[cxx_name = "notifyCopied"]
        fn notify_copied(self: Pin<&mut Self>);

        /// Restart banner: opens the confirm gate.
        #[qinvokable]
        #[cxx_name = "requestRestart"]
        fn request_restart(self: Pin<&mut Self>);

        /// Cancel the restart confirm.
        #[qinvokable]
        #[cxx_name = "dismissRestart"]
        fn dismiss_restart(self: Pin<&mut Self>);

        /// Confirm the restart (POST api/gateway/restart).
        #[qinvokable]
        #[cxx_name = "confirmRestart"]
        fn confirm_restart(self: Pin<&mut Self>);

        /// --settingssmoke only: canned fixture REST, in-memory (no sockets,
        /// no stores).
        #[qinvokable]
        #[cxx_name = "startKeysFixture"]
        fn start_keys_fixture(self: Pin<&mut Self>);
    }
}

/// Rust state behind the `EnvKeys` QObject. Property fields ARE the storage.
pub struct KeysRust {
    categories: QStringList,
    category_counts: QStringList,
    total_count: i32,
    active_category: QString,
    search_query: QString,
    row_keys: QStringList,
    row_headers: QStringList,
    row_categories: QStringList,
    row_descriptions: QStringList,
    row_urls: QStringList,
    row_values: QStringList,
    row_status: QStringList,
    row_is_set: QStringList,
    row_revealed: QStringList,
    row_deleting: QStringList,
    loading: bool,
    error: QString,
    error_auth_stale: bool,
    toast: QString,
    keys_changed: bool,
    restarting: bool,
    restart_confirm_open: bool,
    delete_target: QString,
    add_open: bool,
    adding: bool,
    refresh_seq: i32,
    last_call: QString,
    /// Owned keys engine (tokio sidecar + mpsc snapshot endpoint).
    engine: KeysEngine,
    /// Snapshot channel drained by `pump_keys` on the GUI thread.
    engine_rx: Arc<Mutex<std::sync::mpsc::Receiver<KeysSnapshot>>>,
}

impl Default for KeysRust {
    fn default() -> Self {
        let engine = KeysEngine::with_config(KeysEngineConfig::default());
        let engine_rx = engine.receiver();
        Self {
            categories: QStringList::default(),
            category_counts: QStringList::default(),
            total_count: 0,
            active_category: QString::default(),
            search_query: QString::default(),
            row_keys: QStringList::default(),
            row_headers: QStringList::default(),
            row_categories: QStringList::default(),
            row_descriptions: QStringList::default(),
            row_urls: QStringList::default(),
            row_values: QStringList::default(),
            row_status: QStringList::default(),
            row_is_set: QStringList::default(),
            row_revealed: QStringList::default(),
            row_deleting: QStringList::default(),
            loading: false,
            error: QString::default(),
            error_auth_stale: false,
            toast: QString::default(),
            keys_changed: false,
            restarting: false,
            restart_confirm_open: false,
            delete_target: QString::default(),
            add_open: false,
            adding: false,
            refresh_seq: 0,
            last_call: QString::default(),
            engine,
            engine_rx,
        }
    }
}

impl qobject::EnvKeys {
    // ── invokables ───────────────────────────────────────────────────────

    pub fn pump_keys(mut self: Pin<&mut Self>) {
        let newest = {
            let rx = self.as_ref().rust().engine_rx.clone();
            let guard = rx.lock().expect("keys engine receiver mutex poisoned");
            let mut last: Option<KeysSnapshot> = None;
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
            rust.category_counts = qsl_snap(snapshot.category_counts.iter().map(usize::to_string));
            rust.total_count = i32::try_from(snapshot.total_count).unwrap_or(i32::MAX);
            rust.active_category = QString::from(snapshot.active_category.as_str());
            rust.search_query = QString::from(snapshot.search_query.as_str());
            rust.row_keys = qsl_snap(snapshot.rows.iter().map(|r| r.key.clone()));
            rust.row_headers = qsl_snap(snapshot.rows.iter().map(|r| r.group_header.clone()));
            rust.row_categories = qsl_snap(snapshot.rows.iter().map(|r| r.category.clone()));
            rust.row_descriptions = qsl_snap(snapshot.rows.iter().map(|r| r.description.clone()));
            rust.row_urls = qsl_snap(snapshot.rows.iter().map(|r| r.url.clone()));
            rust.row_values = qsl_snap(snapshot.rows.iter().map(|r| r.value_text.clone()));
            rust.row_status = qsl_snap(
                snapshot
                    .rows
                    .iter()
                    .map(|r| status_label(r.is_set).to_owned()),
            );
            rust.row_is_set = qsl_snap(snapshot.rows.iter().map(|r| r.is_set.to_string()));
            rust.row_revealed = qsl_snap(snapshot.rows.iter().map(|r| r.revealed.to_string()));
            rust.row_deleting = qsl_snap(snapshot.rows.iter().map(|r| r.deleting.to_string()));
            rust.loading = snapshot.loading;
            rust.error = QString::from(snapshot.error.as_str());
            rust.error_auth_stale = snapshot.error_auth_stale;
            rust.toast = QString::from(snapshot.toast.as_str());
            rust.keys_changed = snapshot.keys_changed;
            rust.restarting = snapshot.restarting;
            rust.restart_confirm_open = snapshot.restart_confirm_open;
            rust.delete_target = QString::from(snapshot.delete_target.as_str());
            rust.add_open = snapshot.add_open;
            rust.adding = snapshot.adding;
            rust.refresh_seq = i32::try_from(snapshot.refresh_seq).unwrap_or(i32::MAX);
            rust.last_call = QString::from(snapshot.last_call.as_str());
        });
        self.as_mut().keys_state_changed();
    }

    pub fn activate(mut self: Pin<&mut Self>, profile_id: &QString) {
        self.as_ref()
            .rust()
            .engine
            .activate(&profile_id.to_string());
        self.as_mut().keys_state_changed();
    }

    pub fn refresh(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.refresh();
        self.as_mut().keys_state_changed();
    }

    pub fn set_active_category(mut self: Pin<&mut Self>, category: &QString) {
        self.as_ref()
            .rust()
            .engine
            .set_active_category(&category.to_string());
        self.as_mut().keys_state_changed();
    }

    pub fn set_search_query(mut self: Pin<&mut Self>, query: &QString) {
        self.as_ref()
            .rust()
            .engine
            .set_search_query(&query.to_string());
        self.as_mut().keys_state_changed();
    }

    pub fn open_add(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.open_add();
        self.as_mut().keys_state_changed();
    }

    pub fn dismiss_add(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.dismiss_add();
        self.as_mut().keys_state_changed();
    }

    pub fn add_key(mut self: Pin<&mut Self>, name: &QString, value: &QString) {
        self.as_ref()
            .rust()
            .engine
            .add_key(&name.to_string(), &value.to_string());
        self.as_mut().keys_state_changed();
    }

    pub fn update_key(mut self: Pin<&mut Self>, key: &QString, value: &QString) {
        self.as_ref()
            .rust()
            .engine
            .update_key(&key.to_string(), &value.to_string());
        self.as_mut().keys_state_changed();
    }

    pub fn request_delete(mut self: Pin<&mut Self>, key: &QString) {
        self.as_ref().rust().engine.request_delete(&key.to_string());
        self.as_mut().keys_state_changed();
    }

    pub fn dismiss_delete(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.dismiss_delete();
        self.as_mut().keys_state_changed();
    }

    pub fn confirm_delete(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.confirm_delete();
        self.as_mut().keys_state_changed();
    }

    pub fn reveal(mut self: Pin<&mut Self>, key: &QString) {
        self.as_ref().rust().engine.reveal(&key.to_string());
        self.as_mut().keys_state_changed();
    }

    pub fn hide(mut self: Pin<&mut Self>, key: &QString) {
        self.as_ref().rust().engine.hide(&key.to_string());
        self.as_mut().keys_state_changed();
    }

    pub fn notify_copied(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.notify_copied();
        self.as_mut().keys_state_changed();
    }

    pub fn request_restart(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.request_restart();
        self.as_mut().keys_state_changed();
    }

    pub fn dismiss_restart(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.dismiss_restart();
        self.as_mut().keys_state_changed();
    }

    pub fn confirm_restart(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.confirm_restart();
        self.as_mut().keys_state_changed();
    }

    pub fn start_keys_fixture(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.start_fixture();
        self.as_mut().keys_state_changed();
    }

    // ── helper (GUI thread only) ─────────────────────────────────────────

    fn rust_set(mut self: Pin<&mut Self>, f: impl FnOnce(&mut KeysRust)) {
        f(self.as_mut().rust_mut().get_mut());
    }
}

fn qsl_snap(items: impl IntoIterator<Item = String>) -> QStringList {
    items.into_iter().map(QString::from).collect()
}
