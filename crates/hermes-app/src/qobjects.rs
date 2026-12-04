//! cxx-qt bridges: the Rust-owned QObjects surfaced into QML.
//!
//! QML stays dumb (AGENTS.md): the `App` root object exposes app metadata plus
//! the card-T7 connect state (profiles, probe result, connect form fields,
//! connected state). ALL logic lives in [`crate::connect::ConnectEngine`]; its
//! events are queued and applied to Qt properties here, on the GUI thread, by
//! the `pumpEvents` invokable that a `Timer` in main.qml drives. Properties
//! share one explicit `stateChanged` NOTIFY signal (the cxx-qt qml_features
//! properties pattern); typed `profilesChanged`/`probeFinished`/
//! `connectFinished` signals carry the state transitions.
//!
//! Secrets discipline (AGENTS.md security posture): the SPA-suggested token
//! rides into the QML token field only (mobile TOKEN_ONLY auto-populate
//! parity); nothing is ever logged here.

use core::pin::Pin;
use cxx_qt::CxxQtType;
use cxx_qt_lib::{QString, QStringList};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::connect::{ConnectEngine, EngineEvent, EventKind, ProfilesPayload, UiError};

/// Set once the root QML object instantiated successfully. `--selftest`
/// checks this to prove the engine loaded the window *and* the bridge object
/// is reachable: QML can only call [`qobject::App::mark_qml_ready`] on a
/// resolved `App` type, and it only gets called from the root object's
/// `Component.onCompleted`.
pub static QML_READY: AtomicBool = AtomicBool::new(false);

/// The bridge definition for the application's root QObject.
#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        /// A Qt Core UTF-16 string.
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qstringlist.h");
        /// A Qt Core list of strings (profile/provider lists into QML).
        type QStringList = cxx_qt_lib::QStringList;
    }

    extern "RustQt" {
        /// Root application object: app metadata + card-T7 connect state.
        #[qobject]
        #[qml_element]
        #[qproperty(QString, app_version, cxx_name = "appVersion", READ, NOTIFY = state_changed)]
        // ── busy / progress ──
        #[qproperty(bool, busy, READ, NOTIFY = state_changed)]
        #[qproperty(QString, busy_label, cxx_name = "busyLabel", READ, NOTIFY = state_changed)]
        // ── saved profiles ──
        #[qproperty(bool, profiles_loaded, cxx_name = "profilesLoaded", READ, NOTIFY = state_changed)]
        #[qproperty(QString, store_error, cxx_name = "storeError", READ, NOTIFY = state_changed)]
        #[qproperty(QStringList, profile_ids, cxx_name = "profileIds", READ, NOTIFY = state_changed)]
        #[qproperty(QStringList, profile_names, cxx_name = "profileNames", READ, NOTIFY = state_changed)]
        #[qproperty(QStringList, profile_details, cxx_name = "profileDetails", READ, NOTIFY = state_changed)]
        #[qproperty(QString, selected_connection, cxx_name = "selectedConnection", READ, NOTIFY = state_changed)]
        /// Default connection (connected automatically on launch); empty = none.
        #[qproperty(QString, default_connection, cxx_name = "defaultConnection", READ, NOTIFY = state_changed)]
        // ── probe result ──
        #[qproperty(bool, probe_done, cxx_name = "probeDone", READ, NOTIFY = state_changed)]
        #[qproperty(QString, gate, READ, NOTIFY = state_changed)]
        #[qproperty(QString, auth_mode, cxx_name = "authMode", READ, NOTIFY = state_changed)]
        #[qproperty(QStringList, providers_display, cxx_name = "providersDisplay", READ, NOTIFY = state_changed)]
        #[qproperty(QStringList, providers_names, cxx_name = "providersNames", READ, NOTIFY = state_changed)]
        #[qproperty(QString, selected_provider, cxx_name = "selectedProvider", READ, NOTIFY = state_changed)]
        #[qproperty(QString, suggested_token, cxx_name = "suggestedToken", READ, NOTIFY = state_changed)]
        // ── form error (the stale flag drives the re-auth affordance) ──
        #[qproperty(QString, form_error, cxx_name = "formError", READ, NOTIFY = state_changed)]
        #[qproperty(bool, form_error_auth, cxx_name = "formErrorAuth", READ, NOTIFY = state_changed)]
        /// Saved profile the last failed Connect/Refresh targeted; the stale-token
        /// Refresh button acts on this id (empty = no saved target).
        #[qproperty(QString, failed_connection, cxx_name = "failedConnection", READ, NOTIFY = state_changed)]
        /// Login username of the saved gated profile being re-authenticated;
        /// prefills the sign-in form (empty = nothing to prefill).
        #[qproperty(QString, prefill_username, cxx_name = "prefillUsername", READ, NOTIFY = state_changed)]
        // ── connected state ──
        #[qproperty(bool, connected, READ, NOTIFY = state_changed)]
        #[qproperty(QString, connected_connection, cxx_name = "connectedConnection", READ, NOTIFY = state_changed)]
        #[qproperty(QString, connected_name, cxx_name = "connectedName", READ, NOTIFY = state_changed)]
        #[qproperty(QString, connected_url, cxx_name = "connectedUrl", READ, NOTIFY = state_changed)]
        #[qproperty(QString, connected_auth, cxx_name = "connectedAuth", READ, NOTIFY = state_changed)]
        /// The connected profile offers "Refresh session token" (token mode
        /// only, engine-decided); the banner actions are gated on this.
        #[qproperty(bool, token_refresh_allowed, cxx_name = "tokenRefreshAllowed", READ, NOTIFY = state_changed)]
        /// Why a password or token was not saved on the last connect (empty = nothing to say).
        #[qproperty(QString, connect_notice, cxx_name = "connectNotice", READ, NOTIFY = state_changed)]
        type App = super::AppRust;

        /// Shared property-change notification for every property above.
        #[qsignal]
        #[cxx_name = "stateChanged"]
        fn state_changed(self: Pin<&mut Self>);

        /// Fired when the saved-profile list changed (store load/save/remove).
        #[qsignal]
        #[cxx_name = "profilesChanged"]
        fn profiles_changed(self: Pin<&mut Self>);

        /// Fired when a probe attempt finished (`ok` = gate detected).
        #[qsignal]
        #[cxx_name = "probeFinished"]
        fn probe_finished(self: Pin<&mut Self>, ok: bool);

        /// Fired when a connect/reconnect/refresh attempt finished.
        #[qsignal]
        #[cxx_name = "connectFinished"]
        fn connect_finished(self: Pin<&mut Self>, ok: bool, message: QString);

        /// Called by the root QML object's `Component.onCompleted` once the
        /// application window instantiated (used by the `--selftest` smoke).
        #[qinvokable]
        #[cxx_name = "markQmlReady"]
        fn mark_qml_ready(&self);

        /// Event pump: drains engine results onto the properties (main.qml
        /// `Timer` calls this; all Qt mutations stay on the GUI thread).
        #[qinvokable]
        #[cxx_name = "pumpEvents"]
        fn pump_events(self: Pin<&mut Self>);

        /// (Re)load the saved-profile list from the profile store.
        #[qinvokable]
        fn reload(self: Pin<&mut Self>);

        /// Probe the dashboard URL and detect the auth mode.
        #[qinvokable]
        fn probe(self: Pin<&mut Self>, base_url: &QString);

        /// Connect with the currently probed mode, save the profile, and
        /// switch to the connected state on success.
        #[qinvokable]
        #[cxx_name = "connectNew"]
        fn connect_new(
            self: Pin<&mut Self>,
            name: &QString,
            token: &QString,
            username: &QString,
            password: &QString,
            provider: &QString,
        );

        /// Reconnect from a saved profile (restart parity).
        #[qinvokable]
        #[cxx_name = "connectSaved"]
        fn connect_saved(self: Pin<&mut Self>, profile_id: &QString);

        /// Explicit stale-token recovery for token-mode profiles: re-extract
        /// the SPA token, validate, persist, reconnect (single-shot).
        #[qinvokable]
        #[cxx_name = "refreshSaved"]
        fn refresh_saved(self: Pin<&mut Self>, profile_id: &QString);

        /// Delete a saved connection profile (+ its secrets).
        #[qinvokable]
        #[cxx_name = "removeProfile"]
        fn remove_profile(self: Pin<&mut Self>, profile_id: &QString);

        /// Make a saved profile the default connection (auto-connect on
        /// launch). An empty id clears the default.
        #[qinvokable]
        #[cxx_name = "setDefaultConnection"]
        fn set_default_connection(self: Pin<&mut Self>, profile_id: &QString);

        /// Invalidate the probe result (QML calls it when the URL changes —
        /// a changed URL must be re-probed before connecting).
        #[qinvokable]
        #[cxx_name = "resetProbe"]
        fn reset_probe(self: Pin<&mut Self>);

        /// Leave the connected state back to the connect form (the profile
        /// and its selection stay saved).
        #[qinvokable]
        #[cxx_name = "backToForm"]
        fn back_to_form(self: Pin<&mut Self>);

        /// --screenshot only: offer the token refresh as a token-mode connect
        /// would (the capture has no live connection to derive it from).
        #[qinvokable]
        #[cxx_name = "seedTokenRefreshFixture"]
        fn seed_token_refresh_fixture(self: Pin<&mut Self>);
    }
}

/// Rust state behind the `App` QObject. Field names mirror the Q_PROPERTY
/// declarations (they ARE the property storage).
pub struct AppRust {
    app_version: QString,
    busy: bool,
    busy_label: QString,
    profiles_loaded: bool,
    store_error: QString,
    profile_ids: QStringList,
    profile_names: QStringList,
    profile_details: QStringList,
    selected_connection: QString,
    default_connection: QString,
    probe_done: bool,
    gate: QString,
    auth_mode: QString,
    providers_display: QStringList,
    providers_names: QStringList,
    selected_provider: QString,
    suggested_token: QString,
    form_error: QString,
    form_error_auth: bool,
    failed_connection: QString,
    prefill_username: QString,
    connect_notice: QString,
    connected: bool,
    connected_connection: QString,
    connected_name: QString,
    connected_url: QString,
    connected_auth: QString,
    token_refresh_allowed: bool,
    /// Owned connect engine (tokio sidecar + mpsc endpoint).
    engine: ConnectEngine,
    /// Event channel drained by `pump_events` on the GUI thread.
    engine_rx: Arc<Mutex<std::sync::mpsc::Receiver<EngineEvent>>>,
}

impl Default for AppRust {
    fn default() -> Self {
        let engine = ConnectEngine::new();
        let engine_rx = engine.receiver();
        // Launch auto-connect (QoL t_03e178bc): starts at once when a default
        // connection exists; the busy state shows while it runs.
        let launching = engine.launch_default();
        Self {
            app_version: QString::from(env!("CARGO_PKG_VERSION")),
            busy: launching,
            busy_label: QString::from(if launching {
                "Connecting to the default connection…"
            } else {
                ""
            }),
            profiles_loaded: false,
            store_error: QString::from(""),
            profile_ids: QStringList::default(),
            profile_names: QStringList::default(),
            profile_details: QStringList::default(),
            selected_connection: QString::from(""),
            default_connection: QString::from(""),
            probe_done: false,
            gate: QString::from(""),
            auth_mode: QString::from(""),
            providers_display: QStringList::default(),
            providers_names: QStringList::default(),
            selected_provider: QString::from(""),
            suggested_token: QString::from(""),
            form_error: QString::from(""),
            form_error_auth: false,
            failed_connection: QString::from(""),
            prefill_username: QString::from(""),
            connect_notice: QString::from(""),
            connected: false,
            connected_connection: QString::from(""),
            connected_name: QString::from(""),
            connected_url: QString::from(""),
            connected_auth: QString::from(""),
            token_refresh_allowed: false,
            engine,
            engine_rx,
        }
    }
}

fn qsl(items: impl IntoIterator<Item = String>) -> QStringList {
    items.into_iter().map(QString::from).collect()
}

fn error_parts(error: Option<&UiError>) -> (String, bool) {
    error
        .map(|e| (e.message.clone(), e.auth_stale))
        .unwrap_or_else(|| (String::from("Unknown error"), false))
}

impl qobject::App {
    // ── invokables ───────────────────────────────────────────────────────

    /// Record that QML instantiated the root object.
    pub fn mark_qml_ready(&self) {
        QML_READY.store(true, Ordering::SeqCst);
    }

    /// Drain queued engine events onto the properties.
    pub fn pump_events(mut self: Pin<&mut Self>) {
        let events = {
            let rx = self.as_ref().rust().engine_rx.clone();
            let guard = rx.lock().expect("engine receiver mutex poisoned");
            let mut out = Vec::new();
            while let Ok(event) = guard.try_recv() {
                out.push(event);
            }
            out
        };
        if events.is_empty() {
            return;
        }
        for event in events {
            self.as_mut().apply_event(event);
        }
        self.as_mut().state_changed();
    }

    pub fn reload(self: Pin<&mut Self>) {
        self.as_ref().rust().engine.reload();
    }

    pub fn probe(mut self: Pin<&mut Self>, base_url: &QString) {
        self.as_mut()
            .set_busy(true, "Checking dashboard configuration…");
        self.as_ref().rust().engine.probe(&base_url.to_string());
        self.as_mut().state_changed();
    }

    pub fn connect_new(
        mut self: Pin<&mut Self>,
        name: &QString,
        token: &QString,
        username: &QString,
        password: &QString,
        provider: &QString,
    ) {
        self.as_mut().set_busy(true, "Connecting…");
        self.as_ref().rust().engine.connect(
            &name.to_string(),
            &token.to_string(),
            &username.to_string(),
            &password.to_string(),
            &provider.to_string(),
        );
        self.as_mut().state_changed();
    }

    pub fn connect_saved(mut self: Pin<&mut Self>, profile_id: &QString) {
        self.as_mut().set_busy(true, "Reconnecting…");
        self.as_ref()
            .rust()
            .engine
            .connect_saved(&profile_id.to_string());
        self.as_mut().state_changed();
    }

    pub fn refresh_saved(mut self: Pin<&mut Self>, profile_id: &QString) {
        self.as_mut().set_busy(true, "Refreshing session token…");
        self.as_ref()
            .rust()
            .engine
            .refresh_saved(&profile_id.to_string());
        self.as_mut().state_changed();
    }

    pub fn set_default_connection(self: Pin<&mut Self>, profile_id: &QString) {
        let id = profile_id.to_string();
        let target = if id.is_empty() {
            None
        } else {
            Some(id.as_str())
        };
        self.as_ref().rust().engine.set_default(target);
    }

    pub fn remove_profile(mut self: Pin<&mut Self>, profile_id: &QString) {
        self.as_mut().set_busy(true, "Removing…");
        self.as_ref()
            .rust()
            .engine
            .remove_profile(&profile_id.to_string());
        self.as_mut().state_changed();
    }

    pub fn seed_token_refresh_fixture(mut self: Pin<&mut Self>) {
        self.as_mut()
            .rust_set(|rust| rust.token_refresh_allowed = true);
    }

    pub fn reset_probe(mut self: Pin<&mut Self>) {
        self.as_mut().rust_set(|rust| {
            rust.probe_done = false;
            rust.gate = QString::from("");
            rust.auth_mode = QString::from("");
            rust.providers_display = QStringList::default();
            rust.providers_names = QStringList::default();
            rust.selected_provider = QString::from("");
            rust.suggested_token = QString::from("");
        });
        self.as_mut().state_changed();
    }

    pub fn back_to_form(mut self: Pin<&mut Self>) {
        self.as_mut().rust_set(|rust| rust.connected = false);
        self.as_mut().state_changed();
    }

    // ── property/application helpers (GUI thread only) ───────────────────

    /// Mutate the Rust state through the pinned wrapper in one borrow. The
    /// trailing `state_changed()` emission in each public method notifies QML
    /// (explicit single NOTIFY for all properties).
    fn rust_set(mut self: Pin<&mut Self>, f: impl FnOnce(&mut AppRust)) {
        // cxx-qt 0.10 hands back the Rust state pinned; AppRust is a plain
        // data struct (Unpin), so get_mut() yields the &mut the closure wants.
        f(self.as_mut().rust_mut().get_mut());
    }

    fn set_busy(mut self: Pin<&mut Self>, busy: bool, label: &str) {
        self.as_mut().rust_set(|rust| {
            rust.busy = busy;
            rust.busy_label = QString::from(label);
        });
    }

    fn apply_profiles(mut self: Pin<&mut Self>, payload: &ProfilesPayload) {
        self.as_mut().rust_set(|rust| {
            rust.profile_ids = qsl(payload.profiles.iter().map(|p| p.id.clone()));
            rust.profile_names = qsl(payload.profiles.iter().map(|p| p.name.clone()));
            rust.profile_details = qsl(payload
                .profiles
                .iter()
                .map(|p| format!("{} · {}", p.base_url, p.auth_label)));
            rust.selected_connection =
                QString::from(payload.selected_id.clone().unwrap_or_default());
            rust.default_connection = QString::from(payload.default_id.clone().unwrap_or_default());
            rust.profiles_loaded = true;
            rust.store_error = QString::from("");
        });
    }

    /// Apply one engine event to the properties (GUI thread).
    fn apply_event(mut self: Pin<&mut Self>, event: EngineEvent) {
        match event.kind {
            EventKind::Profiles => {
                if let Some(payload) = &event.profiles {
                    self.as_mut().apply_profiles(payload);
                }
                self.as_mut().profiles_changed();
            }
            EventKind::Default => {
                if event.ok {
                    if let Some(payload) = &event.profiles {
                        self.as_mut().apply_profiles(payload);
                    }
                    self.as_mut().profiles_changed();
                } else {
                    let (message, _) = error_parts(event.error.as_ref());
                    self.as_mut().rust_set(|rust| {
                        rust.form_error = QString::from(message);
                        rust.form_error_auth = false;
                    });
                }
            }
            EventKind::Launching => {
                self.as_mut().rust_set(|rust| {
                    rust.busy = true;
                    rust.busy_label = QString::from("Connecting to the default connection…");
                });
            }
            EventKind::Store => {
                let (message, _) = error_parts(event.error.as_ref());
                self.as_mut().rust_set(|rust| {
                    rust.store_error = QString::from(message);
                    rust.profiles_loaded = true;
                });
                self.as_mut().profiles_changed();
            }
            EventKind::Removed => {
                if let Some(payload) = &event.profiles {
                    self.as_mut().apply_profiles(payload);
                }
                if let Some(removed) = &event.removed_id {
                    let removed_connection = removed.clone();
                    self.as_mut().rust_set(|rust| {
                        if rust.connected_connection.to_string() == removed_connection {
                            rust.connected = false;
                            rust.connected_connection = QString::from("");
                            rust.connected_name = QString::from("");
                            rust.connected_url = QString::from("");
                            rust.connected_auth = QString::from("");
                            rust.token_refresh_allowed = false;
                        }
                    });
                }
                self.as_mut().profiles_changed();
            }
            EventKind::Probe => {
                if event.ok {
                    let payload = event.probe.expect("probe payload on ok Probe");
                    self.as_mut().rust_set(|rust| {
                        rust.busy = false;
                        rust.prefill_username =
                            QString::from(payload.username.clone().unwrap_or_default());
                        rust.probe_done = true;
                        rust.gate = QString::from(payload.gate_label);
                        rust.auth_mode = QString::from(payload.auth_mode);
                        rust.providers_display =
                            qsl(payload.providers.iter().map(|p| p.display.clone()));
                        rust.providers_names =
                            qsl(payload.providers.iter().map(|p| p.name.clone()));
                        rust.selected_provider =
                            QString::from(payload.selected_provider.unwrap_or_default());
                        rust.suggested_token =
                            QString::from(payload.suggested_token.unwrap_or_default());
                        rust.form_error = QString::from("");
                        rust.form_error_auth = false;
                    });
                } else {
                    let (message, stale) = error_parts(event.error.as_ref());
                    self.as_mut().rust_set(|rust| {
                        rust.busy = false;
                        rust.probe_done = false;
                        rust.form_error = QString::from(message);
                        rust.form_error_auth = stale;
                    });
                }
                self.as_mut().probe_finished(event.ok);
            }
            EventKind::Connect | EventKind::Refresh => {
                self.as_mut().rust_set(|rust| rust.busy = false);
                if event.ok {
                    let profile = event.profile.expect("profile on ok Connect/Refresh");
                    let notice = QString::from(event.notice.clone().unwrap_or_default());
                    self.as_mut().rust_set(|rust| {
                        rust.connect_notice = notice;
                        rust.connected = true;
                        rust.connected_connection = QString::from(profile.id.clone());
                        rust.connected_name = QString::from(profile.name.clone());
                        rust.connected_url = QString::from(profile.base_url.clone());
                        rust.connected_auth = QString::from(profile.auth_label);
                        rust.token_refresh_allowed = profile.token_refresh;
                        rust.form_error = QString::from("");
                        rust.form_error_auth = false;
                        rust.failed_connection = QString::from("");
                    });
                    self.as_mut().connect_finished(true, QString::from(""));
                } else {
                    let (message, stale) = error_parts(event.error.as_ref());
                    let target = QString::from(event.target_id.clone().unwrap_or_default());
                    self.as_mut().rust_set(|rust| {
                        rust.connect_notice = QString::from("");
                        rust.connected = false;
                        rust.token_refresh_allowed = false;
                        rust.form_error = QString::from(message.clone());
                        rust.form_error_auth = stale;
                        rust.failed_connection = target;
                    });
                    self.as_mut()
                        .connect_finished(false, QString::from(message));
                }
            }
        }
    }
}
