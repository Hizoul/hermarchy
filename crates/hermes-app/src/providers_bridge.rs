//! E3.8 Providers bridge — the QObject wiring the providers + credentials-pool
//! engine ([`crate::providers`]) into QML. Split mirrors config/logs/cron:
//! ALL logic lives in the Qt-free engine; this file only binds snapshots to
//! Qt properties and forwards GUI-side commands. Rows render from parallel
//! QStringLists (cxx-qt 0.10 has no list-model surface — the config bridge
//! decision). Booleans ride as `"true"`/`"false"` strings inside lists.
//!
//! The pool API key crosses this boundary exactly once, as the
//! `addCredential` argument, and is forwarded straight into the engine op;
//! nothing here stores or logs it.

use core::pin::Pin;
use cxx_qt::CxxQtType;
use cxx_qt_lib::{QString, QStringList};
use std::sync::{Arc, Mutex};

use crate::providers::{ProvidersEngine, ProvidersEngineConfig, ProvidersSnapshot};

/// The bridge definition for the providers QObject.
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
        /// Providers + credentials-pool state and the engine handle (E3.8).
        #[qobject]
        #[qml_element]
        // ── OAuth provider rows (parallel arrays) ──
        #[qproperty(QStringList, provider_ids, cxx_name = "providerIds", READ, NOTIFY = providers_changed)]
        #[qproperty(QStringList, provider_names, cxx_name = "providerNames", READ, NOTIFY = providers_changed)]
        #[qproperty(QStringList, provider_flows, cxx_name = "providerFlows", READ, NOTIFY = providers_changed)]
        #[qproperty(QStringList, provider_status_labels, cxx_name = "providerStatusLabels", READ, NOTIFY = providers_changed)]
        #[qproperty(QStringList, provider_tones, cxx_name = "providerTones", READ, NOTIFY = providers_changed)]
        #[qproperty(QStringList, provider_source_labels, cxx_name = "providerSourceLabels", READ, NOTIFY = providers_changed)]
        #[qproperty(QStringList, provider_actions, cxx_name = "providerActions", READ, NOTIFY = providers_changed)]
        #[qproperty(QStringList, provider_hints, cxx_name = "providerHints", READ, NOTIFY = providers_changed)]
        #[qproperty(QStringList, provider_cli_commands, cxx_name = "providerCliCommands", READ, NOTIFY = providers_changed)]
        #[qproperty(bool, providers_loading, cxx_name = "providersLoading", READ, NOTIFY = providers_changed)]
        #[qproperty(QString, providers_error, cxx_name = "providersError", READ, NOTIFY = providers_changed)]
        #[qproperty(bool, providers_error_auth_stale, cxx_name = "providersErrorAuthStale", READ, NOTIFY = providers_changed)]
        #[qproperty(QString, acting_id, cxx_name = "actingId", READ, NOTIFY = providers_changed)]
        #[qproperty(QString, toast, READ, NOTIFY = providers_changed)]
        // ── re-auth flow panel ──
        #[qproperty(QString, flow_phase, cxx_name = "flowPhase", READ, NOTIFY = providers_changed)]
        #[qproperty(QString, flow_provider_id, cxx_name = "flowProviderId", READ, NOTIFY = providers_changed)]
        #[qproperty(QString, flow_provider_name, cxx_name = "flowProviderName", READ, NOTIFY = providers_changed)]
        #[qproperty(QString, flow_auth_url, cxx_name = "flowAuthUrl", READ, NOTIFY = providers_changed)]
        #[qproperty(QString, flow_user_code, cxx_name = "flowUserCode", READ, NOTIFY = providers_changed)]
        #[qproperty(QString, flow_verification_url, cxx_name = "flowVerificationUrl", READ, NOTIFY = providers_changed)]
        #[qproperty(QString, flow_expires_text, cxx_name = "flowExpiresText", READ, NOTIFY = providers_changed)]
        #[qproperty(QString, flow_status, cxx_name = "flowStatus", READ, NOTIFY = providers_changed)]
        #[qproperty(QString, flow_status_label, cxx_name = "flowStatusLabel", READ, NOTIFY = providers_changed)]
        #[qproperty(QString, flow_error, cxx_name = "flowError", READ, NOTIFY = providers_changed)]
        #[qproperty(QString, flow_cli_command, cxx_name = "flowCliCommand", READ, NOTIFY = providers_changed)]
        #[qproperty(QString, flow_code_input, cxx_name = "flowCodeInput", READ, NOTIFY = providers_changed)]
        // ── credentials pool rows (parallel arrays) ──
        #[qproperty(QStringList, pool_providers, cxx_name = "poolProviders", READ, NOTIFY = providers_changed)]
        #[qproperty(QStringList, pool_indexes, cxx_name = "poolIndexes", READ, NOTIFY = providers_changed)]
        #[qproperty(QStringList, pool_removable, cxx_name = "poolRemovable", READ, NOTIFY = providers_changed)]
        #[qproperty(QStringList, pool_labels, cxx_name = "poolLabels", READ, NOTIFY = providers_changed)]
        #[qproperty(QStringList, pool_previews, cxx_name = "poolPreviews", READ, NOTIFY = providers_changed)]
        #[qproperty(QStringList, pool_auth_types, cxx_name = "poolAuthTypes", READ, NOTIFY = providers_changed)]
        #[qproperty(QStringList, pool_statuses, cxx_name = "poolStatuses", READ, NOTIFY = providers_changed)]
        #[qproperty(bool, pool_loading, cxx_name = "poolLoading", READ, NOTIFY = providers_changed)]
        #[qproperty(bool, pool_adding, cxx_name = "poolAdding", READ, NOTIFY = providers_changed)]
        #[qproperty(QString, pool_error, cxx_name = "poolError", READ, NOTIFY = providers_changed)]
        #[qproperty(i32, pool_added_seq, cxx_name = "poolAddedSeq", READ, NOTIFY = providers_changed)]
        // ── completed refresh passes + the last fixture call (smoke proof) ──
        #[qproperty(i32, refresh_seq, cxx_name = "refreshSeq", READ, NOTIFY = providers_changed)]
        #[qproperty(QString, last_call, cxx_name = "lastCall", READ, NOTIFY = providers_changed)]
        type Providers = super::ProvidersRust;

        /// Shared property-change notification for every property above.
        #[qsignal]
        #[cxx_name = "providersChanged"]
        fn providers_changed(self: Pin<&mut Self>);

        /// Snapshot pump: drains engine snapshots onto the properties (the
        /// shell's 33 ms Timer calls it; all Qt mutations stay on the GUI thread).
        #[qinvokable]
        #[cxx_name = "pumpProviders"]
        fn pump_providers(self: Pin<&mut Self>);

        /// Attach to a saved connection profile (empty id = the selected one).
        #[qinvokable]
        #[cxx_name = "activate"]
        fn activate(self: Pin<&mut Self>, profile_id: &QString);

        /// Fresh load of the provider catalog and the credentials pool.
        #[qinvokable]
        #[cxx_name = "refresh"]
        fn refresh(self: Pin<&mut Self>);

        /// Connect a provider: pkce/device_code start a flow; external shows
        /// the CLI command (no network).
        #[qinvokable]
        #[cxx_name = "startFlow"]
        fn start_flow(self: Pin<&mut Self>, provider_id: &QString);

        /// Edit the pasted authorization code (no network).
        #[qinvokable]
        #[cxx_name = "setCodeInput"]
        fn set_code_input(self: Pin<&mut Self>, code: &QString);

        /// Deliver the pasted code (pkce).
        #[qinvokable]
        #[cxx_name = "submitCode"]
        fn submit_code(self: Pin<&mut Self>);

        /// Abandon the in-flight flow (stops polling; cancels the session).
        #[qinvokable]
        #[cxx_name = "cancelFlow"]
        fn cancel_flow(self: Pin<&mut Self>);

        /// Close a finished or failed flow panel (no network).
        #[qinvokable]
        #[cxx_name = "dismissFlow"]
        fn dismiss_flow(self: Pin<&mut Self>);

        /// Disconnect a provider's app-managed credentials (QML confirms first).
        #[qinvokable]
        #[cxx_name = "disconnect"]
        fn disconnect(self: Pin<&mut Self>, provider_id: &QString);

        /// Add one pooled credential. The key is forwarded once and never kept.
        #[qinvokable]
        #[cxx_name = "addCredential"]
        fn add_credential(
            self: Pin<&mut Self>,
            provider: &QString,
            api_key: &QString,
            label: &QString,
        );

        /// Remove one pooled credential by its index (QML confirms first).
        #[qinvokable]
        #[cxx_name = "removeCredential"]
        fn remove_credential(self: Pin<&mut Self>, provider: &QString, index: i32);

        /// Consume the toast (ToastEffect parity).
        #[qinvokable]
        #[cxx_name = "clearToast"]
        fn clear_toast(self: Pin<&mut Self>);

        /// --settingssmoke only: canned fixture REST, in-memory (no sockets).
        #[qinvokable]
        #[cxx_name = "startProvidersFixture"]
        fn start_providers_fixture(self: Pin<&mut Self>);
    }
}

/// Rust state behind the `Providers` QObject. Property fields ARE the storage.
pub struct ProvidersRust {
    provider_ids: QStringList,
    provider_names: QStringList,
    provider_flows: QStringList,
    provider_status_labels: QStringList,
    provider_tones: QStringList,
    provider_source_labels: QStringList,
    provider_actions: QStringList,
    provider_hints: QStringList,
    provider_cli_commands: QStringList,
    providers_loading: bool,
    providers_error: QString,
    providers_error_auth_stale: bool,
    acting_id: QString,
    toast: QString,
    flow_phase: QString,
    flow_provider_id: QString,
    flow_provider_name: QString,
    flow_auth_url: QString,
    flow_user_code: QString,
    flow_verification_url: QString,
    flow_expires_text: QString,
    flow_status: QString,
    flow_status_label: QString,
    flow_error: QString,
    flow_cli_command: QString,
    flow_code_input: QString,
    pool_providers: QStringList,
    pool_indexes: QStringList,
    pool_removable: QStringList,
    pool_labels: QStringList,
    pool_previews: QStringList,
    pool_auth_types: QStringList,
    pool_statuses: QStringList,
    pool_loading: bool,
    pool_adding: bool,
    pool_error: QString,
    pool_added_seq: i32,
    refresh_seq: i32,
    last_call: QString,
    /// Owned providers engine (tokio sidecar + mpsc snapshot endpoint).
    engine: ProvidersEngine,
    /// Snapshot channel drained by `pump_providers` on the GUI thread.
    engine_rx: Arc<Mutex<std::sync::mpsc::Receiver<ProvidersSnapshot>>>,
}

impl Default for ProvidersRust {
    fn default() -> Self {
        let engine = ProvidersEngine::with_config(ProvidersEngineConfig::default());
        let engine_rx = engine.receiver();
        Self {
            provider_ids: QStringList::default(),
            provider_names: QStringList::default(),
            provider_flows: QStringList::default(),
            provider_status_labels: QStringList::default(),
            provider_tones: QStringList::default(),
            provider_source_labels: QStringList::default(),
            provider_actions: QStringList::default(),
            provider_hints: QStringList::default(),
            provider_cli_commands: QStringList::default(),
            providers_loading: false,
            providers_error: QString::default(),
            providers_error_auth_stale: false,
            acting_id: QString::default(),
            toast: QString::default(),
            flow_phase: QString::from("idle"),
            flow_provider_id: QString::default(),
            flow_provider_name: QString::default(),
            flow_auth_url: QString::default(),
            flow_user_code: QString::default(),
            flow_verification_url: QString::default(),
            flow_expires_text: QString::default(),
            flow_status: QString::default(),
            flow_status_label: QString::default(),
            flow_error: QString::default(),
            flow_cli_command: QString::default(),
            flow_code_input: QString::default(),
            pool_providers: QStringList::default(),
            pool_indexes: QStringList::default(),
            pool_removable: QStringList::default(),
            pool_labels: QStringList::default(),
            pool_previews: QStringList::default(),
            pool_auth_types: QStringList::default(),
            pool_statuses: QStringList::default(),
            pool_loading: false,
            pool_adding: false,
            pool_error: QString::default(),
            pool_added_seq: 0,
            refresh_seq: 0,
            last_call: QString::default(),
            engine,
            engine_rx,
        }
    }
}

impl qobject::Providers {
    // ── invokables ───────────────────────────────────────────────────────

    pub fn pump_providers(mut self: Pin<&mut Self>) {
        let newest = {
            let rx = self.as_ref().rust().engine_rx.clone();
            let guard = rx.lock().expect("providers engine receiver mutex poisoned");
            let mut last: Option<ProvidersSnapshot> = None;
            while let Ok(snapshot) = guard.try_recv() {
                last = Some(snapshot);
            }
            last
        };
        let Some(snapshot) = newest else {
            return;
        };
        self.as_mut().rust_set(|rust| {
            let providers = &snapshot.providers;
            rust.provider_ids = qsl(providers.iter().map(|p| p.id.clone()));
            rust.provider_names = qsl(providers.iter().map(|p| p.name.clone()));
            rust.provider_flows = qsl(providers.iter().map(|p| p.flow.clone()));
            rust.provider_status_labels = qsl(providers.iter().map(|p| p.status_label.clone()));
            rust.provider_tones = qsl(providers.iter().map(|p| p.tone.clone()));
            rust.provider_source_labels = qsl(providers.iter().map(|p| p.source_label.clone()));
            rust.provider_actions = qsl(providers.iter().map(|p| p.action.clone()));
            rust.provider_hints = qsl(providers.iter().map(|p| p.hint.clone()));
            rust.provider_cli_commands = qsl(providers.iter().map(|p| p.cli_command.clone()));
            rust.providers_loading = snapshot.loading;
            rust.providers_error = QString::from(snapshot.error.as_str());
            rust.providers_error_auth_stale = snapshot.error_auth_stale;
            rust.acting_id = QString::from(snapshot.acting_id.as_str());
            rust.toast = QString::from(snapshot.toast.as_str());
            let f = &snapshot.flow;
            rust.flow_phase = QString::from(f.phase.as_str());
            rust.flow_provider_id = QString::from(f.provider_id.as_str());
            rust.flow_provider_name = QString::from(f.provider_name.as_str());
            rust.flow_auth_url = QString::from(f.auth_url.as_str());
            rust.flow_user_code = QString::from(f.user_code.as_str());
            rust.flow_verification_url = QString::from(f.verification_url.as_str());
            rust.flow_expires_text = QString::from(f.expires_text.as_str());
            rust.flow_status = QString::from(f.status.as_str());
            rust.flow_status_label = QString::from(f.status_label.as_str());
            rust.flow_error = QString::from(f.error.as_str());
            rust.flow_cli_command = QString::from(f.cli_command.as_str());
            rust.flow_code_input = QString::from(f.code_input.as_str());
            let pool = &snapshot.pool;
            rust.pool_providers = qsl(pool.iter().map(|r| r.provider.clone()));
            rust.pool_indexes = qsl(pool.iter().map(|r| r.index.to_string()));
            rust.pool_removable = qsl(pool.iter().map(|r| r.removable.to_string()));
            rust.pool_labels = qsl(pool.iter().map(|r| r.label.clone()));
            rust.pool_previews = qsl(pool.iter().map(|r| r.token_preview.clone()));
            rust.pool_auth_types = qsl(pool.iter().map(|r| r.auth_type.clone()));
            rust.pool_statuses = qsl(pool.iter().map(|r| r.last_status.clone()));
            rust.pool_loading = snapshot.pool_loading;
            rust.pool_adding = snapshot.pool_adding;
            rust.pool_error = QString::from(snapshot.pool_error.as_str());
            rust.pool_added_seq = i32::try_from(snapshot.pool_added_seq).unwrap_or(i32::MAX);
            rust.refresh_seq = i32::try_from(snapshot.refresh_seq).unwrap_or(i32::MAX);
            rust.last_call = QString::from(snapshot.last_call.as_str());
        });
        self.as_mut().providers_changed();
    }

    pub fn activate(mut self: Pin<&mut Self>, profile_id: &QString) {
        self.as_ref()
            .rust()
            .engine
            .activate(&profile_id.to_string());
        self.as_mut().providers_changed();
    }

    pub fn refresh(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.refresh();
        self.as_mut().providers_changed();
    }

    pub fn start_flow(mut self: Pin<&mut Self>, provider_id: &QString) {
        self.as_ref()
            .rust()
            .engine
            .start_flow(&provider_id.to_string());
        self.as_mut().providers_changed();
    }

    pub fn set_code_input(mut self: Pin<&mut Self>, code: &QString) {
        self.as_ref()
            .rust()
            .engine
            .set_code_input(&code.to_string());
        self.as_mut().providers_changed();
    }

    pub fn submit_code(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.submit_code();
        self.as_mut().providers_changed();
    }

    pub fn cancel_flow(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.cancel_flow();
        self.as_mut().providers_changed();
    }

    pub fn dismiss_flow(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.dismiss_flow();
        self.as_mut().providers_changed();
    }

    pub fn disconnect(mut self: Pin<&mut Self>, provider_id: &QString) {
        self.as_ref()
            .rust()
            .engine
            .disconnect(&provider_id.to_string());
        self.as_mut().providers_changed();
    }

    pub fn add_credential(
        mut self: Pin<&mut Self>,
        provider: &QString,
        api_key: &QString,
        label: &QString,
    ) {
        self.as_ref().rust().engine.add_credential(
            &provider.to_string(),
            &api_key.to_string(),
            &label.to_string(),
        );
        self.as_mut().providers_changed();
    }

    pub fn remove_credential(mut self: Pin<&mut Self>, provider: &QString, index: i32) {
        self.as_ref()
            .rust()
            .engine
            .remove_credential(&provider.to_string(), i64::from(index));
        self.as_mut().providers_changed();
    }

    pub fn clear_toast(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.clear_toast();
        self.as_mut().providers_changed();
    }

    pub fn start_providers_fixture(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.start_fixture();
        self.as_mut().providers_changed();
    }

    // ── helper (GUI thread only) ─────────────────────────────────────────

    fn rust_set(mut self: Pin<&mut Self>, f: impl FnOnce(&mut ProvidersRust)) {
        f(self.as_mut().rust_mut().get_mut());
    }
}

fn qsl(items: impl IntoIterator<Item = String>) -> QStringList {
    items
        .into_iter()
        .map(|s| QString::from(s.as_str()))
        .collect()
}
