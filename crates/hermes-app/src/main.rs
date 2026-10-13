//! rusty-hermes desktop control panel — binary entry point.
//!
//! T2 smoke shell: `QGuiApplication` + `QQmlApplicationEngine` + one embedded
//! `main.qml`; the Rust-owned QObjects live in `qobjects.rs`. `--selftest`
//! runs the headless smoke from card T2: offscreen platform plugin, load the
//! root QML, verify the root object instantiated through the bridge, exit 0.

mod qobjects;

use cxx_qt_lib::{QGuiApplication, QQmlApplicationEngine, QUrl};
use std::sync::atomic::Ordering;

use crate::qobjects::QML_READY;

/// URI of the QML module registered in `build.rs` (must match `QmlModule`).
const QML_MODULE_URI: &str = "com.m57.rustyhermes";

fn main() {
    let selftest = std::env::args().any(|arg| arg == "--selftest");

    if selftest {
        // Headless smoke: force the offscreen platform plugin unless the
        // caller already picked one. QApplication resolves this env when it
        // selects the platform plugin at startup.
        if std::env::var_os("QT_QPA_PLATFORM").is_none() {
            // SAFETY: single-threaded startup, before any Qt object exists;
            // edition-2024 simply marks this operation unsafe.
            unsafe { std::env::set_var("QT_QPA_PLATFORM", "offscreen") };
        }
    }

    // QGuiApplication must exist before the engine is created.
    let mut qt_app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();

    if let Some(engine) = engine.as_mut() {
        // load() instantiates the object tree synchronously; the bridge
        // object marks us ready from the root QML's Component.onCompleted.
        engine.load(&QUrl::from(&format!(
            "qrc:/qt/qml/{QML_MODULE_URI}/qml/main.qml"
        )));
    }

    if selftest {
        if !QML_READY.load(Ordering::SeqCst) {
            eprintln!("selftest FAILED: root QML object did not instantiate");
            std::process::exit(1);
        }
        println!(
            "selftest ok: QML root window instantiated, appVersion {}",
            env!("CARGO_PKG_VERSION")
        );
        return;
    }

    if let Some(qt_app) = qt_app.as_mut() {
        qt_app.exec();
    }
}