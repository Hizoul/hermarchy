//! MCP servers bridge — the QObject wiring the MCP engine ([`crate::mcp`])
//! into QML. Logic lives in the Qt-free engine; this file only binds the
//! snapshot to Qt properties and forwards GUI commands (plugins_bridge.rs
//! shape). The card list travels as JSON text (`serversJson`).

use core::pin::Pin;
use cxx_qt::CxxQtType;
use cxx_qt_lib::QString;
use std::sync::{Arc, Mutex};

use crate::mcp::{McpEngine, McpEngineConfig, McpSnapshot};

/// The bridge definition for the Mcp QObject.
#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        /// A Qt Core UTF-16 string.
        type QString = cxx_qt_lib::QString;
    }

    extern "RustQt" {
        /// MCP servers section state + the engine handle (mobile #419).
        #[qobject]
        #[qml_element]
        /// Server cards: JSON array (see `mcp::card_json`).
        #[qproperty(QString, servers_json, cxx_name = "serversJson", READ, NOTIFY = mcp_changed)]
        #[qproperty(QString, runtime_error, cxx_name = "runtimeError", READ, NOTIFY = mcp_changed)]
        #[qproperty(bool, runtime_known, cxx_name = "runtimeKnown", READ, NOTIFY = mcp_changed)]
        #[qproperty(bool, loading, READ, NOTIFY = mcp_changed)]
        #[qproperty(QString, error, READ, NOTIFY = mcp_changed)]
        #[qproperty(
            bool,
            error_auth_stale,
            cxx_name = "errorAuthStale",
            READ,
            NOTIFY = mcp_changed
        )]
        #[qproperty(i32, refresh_seq, cxx_name = "refreshSeq", READ, NOTIFY = mcp_changed)]
        type Mcp = super::McpRust;

        /// Shared property-change notification for every property above.
        #[qsignal]
        #[cxx_name = "mcpChanged"]
        fn mcp_changed(self: Pin<&mut Self>);

        /// Drain the engine's newest snapshot onto the properties (GUI timer).
        #[qinvokable]
        #[cxx_name = "pumpMcp"]
        fn pump_mcp(self: Pin<&mut Self>);

        /// Attach to a saved connection profile (empty = the selected one).
        #[qinvokable]
        #[cxx_name = "activate"]
        fn activate(self: Pin<&mut Self>, profile_id: &QString);

        #[qinvokable]
        #[cxx_name = "refresh"]
        fn refresh(self: Pin<&mut Self>);
    }
}

/// Rust state behind the `Mcp` QObject. Property fields ARE the storage.
pub struct McpRust {
    servers_json: QString,
    runtime_error: QString,
    runtime_known: bool,
    loading: bool,
    error: QString,
    error_auth_stale: bool,
    refresh_seq: i32,
    /// Owned MCP engine (tokio sidecar + mpsc snapshot endpoint).
    engine: McpEngine,
    /// Snapshot channel drained by `pump_mcp` on the GUI thread.
    engine_rx: Arc<Mutex<std::sync::mpsc::Receiver<McpSnapshot>>>,
}

impl Default for McpRust {
    fn default() -> Self {
        let engine = McpEngine::with_config(McpEngineConfig::default());
        let engine_rx = engine.receiver();
        Self {
            servers_json: QString::from("[]"),
            runtime_error: QString::default(),
            runtime_known: false,
            loading: false,
            error: QString::default(),
            error_auth_stale: false,
            refresh_seq: 0,
            engine,
            engine_rx,
        }
    }
}

impl qobject::Mcp {
    pub fn pump_mcp(mut self: Pin<&mut Self>) {
        let newest = {
            let rx = self.as_ref().rust().engine_rx.clone();
            let guard = rx.lock().expect("mcp engine receiver mutex poisoned");
            let mut last: Option<McpSnapshot> = None;
            while let Ok(snapshot) = guard.try_recv() {
                last = Some(snapshot);
            }
            last
        };
        let Some(snapshot) = newest else {
            return;
        };
        self.as_mut().rust_set(|rust| {
            rust.servers_json = QString::from(snapshot.servers_json.as_str());
            rust.runtime_error = QString::from(snapshot.runtime_error.as_str());
            rust.runtime_known = snapshot.runtime_known;
            rust.loading = snapshot.loading;
            rust.error = QString::from(snapshot.error.as_str());
            rust.error_auth_stale = snapshot.error_auth_stale;
            rust.refresh_seq = i32::try_from(snapshot.refresh_seq).unwrap_or(i32::MAX);
        });
        self.as_mut().mcp_changed();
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

    // ── helper (GUI thread only) ─────────────────────────────────────────

    fn rust_set(mut self: Pin<&mut Self>, f: impl FnOnce(&mut McpRust)) {
        f(self.as_mut().rust_mut().get_mut());
    }
}
