//! cxx-qt bridges: the Rust-owned QObjects surfaced into QML.
//!
//! QML stays dumb (AGENTS.md): the `App` root object only exposes app
//! metadata as a `Q_PROPERTY` plus the selftest marker invokable. Logic
//! arrives with later cards as typed signals/slots through this module.

use std::sync::atomic::{AtomicBool, Ordering};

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
    }

    extern "RustQt" {
        /// Root application object; exposes static app metadata to QML.
        #[qobject]
        #[qml_element]
        #[qproperty(QString, app_version)]
        #[namespace = "rusty_hermes"]
        type App = super::AppRust;

        /// Called by the root QML object's `Component.onCompleted` once the
        /// application window instantiated (used by the `--selftest` smoke).
        #[qinvokable]
        #[cxx_name = "markQmlReady"]
        fn mark_qml_ready(&self);
    }
}

use cxx_qt_lib::QString;

/// Rust state behind the `App` QObject.
pub struct AppRust {
    app_version: QString,
}

impl Default for AppRust {
    fn default() -> Self {
        Self {
            app_version: QString::from(env!("CARGO_PKG_VERSION")),
        }
    }
}

impl qobject::App {
    /// Record that QML instantiated the root object.
    pub fn mark_qml_ready(&self) {
        QML_READY.store(true, Ordering::SeqCst);
    }
}
