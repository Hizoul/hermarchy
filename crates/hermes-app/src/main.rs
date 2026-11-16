//! Hermarchy desktop control panel — binary entry point.
//!
//! T2 smoke shell: `QGuiApplication` + `QQmlApplicationEngine` + one embedded
//! `main.qml`; the Rust-owned QObjects live in `qobjects.rs`. `--selftest`
//! runs the headless smoke from card T2: offscreen platform plugin, load the
//! root QML, verify the root object instantiated through the bridge, exit 0.

// Some engine helpers (cost_per_api_call, cache_key) are pinned by tests and
// have no screen consumer yet; the rest is live through analytics_bridge.
#[allow(dead_code)]
mod analytics;
mod analytics_bridge;
mod analytics_models;
mod chat;
mod chat_bridge;
mod chat_engine;
mod chat_export;
mod chat_model;
mod chat_prompts;
mod chat_rows;
mod chat_terminal;
mod chrome;
mod config;
mod config_bridge;
mod connect;
mod cron;
mod cron_bridge;
mod drafts;
mod kanban;
mod kanban_boards;
mod kanban_bridge;
mod kanban_events;
mod kanban_inbox;
mod kanban_log;
mod kanban_nav;
mod kanban_prefs;
mod kanban_tabs;
mod keys;
mod keys_bridge;
mod live_work;
mod local_time;
mod logs;
mod logs_bridge;
mod markdown;
mod mcp;
mod mcp_bridge;
mod media;
mod model;
mod model_bridge;
mod notify;
mod plugins;
mod plugins_bridge;
mod providers;
mod providers_bridge;
mod qobjects;
mod screenshot;
mod send_queue;
mod sessions;
mod sessions_bridge;
mod settings;
mod settings_bridge;
mod settings_sections;
mod settings_smoke;
mod shell;
mod shortcuts;
mod skills;
mod skills_bridge;
mod slash;
mod stream_gate;
mod switcher;
mod theme;
mod toolsets;
mod toolsets_bridge;
mod usage;
mod window_alert;
mod worker_bridge;
mod worker_view;

use cxx_qt_lib::{QFont, QGuiApplication, QQmlApplicationEngine, QString, QUrl};
use std::sync::atomic::Ordering;

use crate::analytics_bridge::{ANALYTICSSMOKE_DONE, ANALYTICSSMOKE_FAILED, ANALYTICSSMOKE_REPORT};
use crate::chat_bridge::{CHATSMOKE_DONE, CHATSMOKE_FAILED, CHATSMOKE_REPORT};
use crate::cron_bridge::{CRONSMOKE_DONE, CRONSMOKE_FAILED, CRONSMOKE_REPORT};
use crate::kanban_bridge::{KANBANSMOKE_DONE, KANBANSMOKE_FAILED, KANBANSMOKE_REPORT};
use crate::logs_bridge::{LOGSSMOKE_DONE, LOGSSMOKE_FAILED, LOGSSMOKE_REPORT};
use crate::qobjects::QML_READY;
use crate::sessions_bridge::{SESSIONSMOKE_DONE, SESSIONSMOKE_FAILED, SESSIONSMOKE_REPORT};
use crate::settings_bridge::{SETTINGSMOKE_DONE, SETTINGSMOKE_FAILED, SETTINGSMOKE_REPORT};
use crate::shell::{SELFTEST_DONE, SELFTEST_FAILED, SELFTEST_REPORT};

/// URI of the QML module registered in `build.rs` (must match `QmlModule`).
const QML_MODULE_URI: &str = "click.mmb2.hermarchy";

/// qrc URL of the root QML file. Chatsmoke / sessionsmoke / logssmoke /
/// cronsmoke / kanbansmoke / settingssmoke / analyticssmoke load their own
/// driver roots. Note the module URI's dots become path segments: the qrc
/// registers under /qt/qml/click/mmb2/hermarchy/…, matching the cxx-qt
/// cargo_without_cmake example.
fn qml_main_url(
    chatsmoke: bool,
    sessionsmoke: bool,
    logssmoke: bool,
    cronsmoke: bool,
    kanbansmoke: bool,
    settingssmoke: bool,
    analyticssmoke: bool,
) -> String {
    let page = if analyticssmoke {
        "AnalyticsSmoke.qml"
    } else if chatsmoke {
        "ChatSmoke.qml"
    } else if sessionsmoke {
        "SessionsSmoke.qml"
    } else if logssmoke {
        "LogsSmoke.qml"
    } else if cronsmoke {
        "CronSmoke.qml"
    } else if kanbansmoke {
        "KanbanSmoke.qml"
    } else if settingssmoke {
        "SettingsSmoke.qml"
    } else {
        "main.qml"
    };
    // The qml_files keep their repo-relative path segment under the module
    // URI (qt_add_qml_module / QmlModule: qml/<file> lives at
    // qrc:/qt/qml/<uri>/qml/<file>) — the file NOT found error is silent.
    format!(
        "qrc:/qt/qml/{}/qml/{page}",
        QML_MODULE_URI.replace('.', "/")
    )
}

/// qrc URL of the `--screenshot` capture root (qml/Screenshot.qml).
fn screenshot_qml_url() -> String {
    format!(
        "qrc:/qt/qml/{}/qml/Screenshot.qml",
        QML_MODULE_URI.replace('.', "/")
    )
}

fn main() {
    connect::install_session_rotation_hook();
    // Qt's font database logs "OpenType support missing ... script 18" (script 18
    // = Sinhala) for installed monospace faces while it resolves the generic
    // "monospace" family. It is a font-selection notice, not a rendering failure.
    // Silence only that category; other Qt warnings stay visible. Set before any
    // Qt object exists and only when the user has not set rules.
    if std::env::var_os("QT_LOGGING_RULES").is_none() {
        // SAFETY: single-threaded startup, before any Qt object or thread exists.
        unsafe { std::env::set_var("QT_LOGGING_RULES", "qt.text.font.db.warning=false") };
    }
    // Parse and isolate BEFORE any Qt object exists (card Q0 --screenshot).
    let screenshot = match screenshot::parse_args(&std::env::args().collect::<Vec<_>>()) {
        Ok(request) => request,
        Err(message) => {
            eprintln!("screenshot FAILED: {message}");
            std::process::exit(2);
        }
    };
    if let Some(request) = &screenshot
        && let Err(err) = screenshot::prepare(request)
    {
        eprintln!("screenshot FAILED: cannot prepare the temp state: {err}");
        std::process::exit(1);
    }
    // `--demo` (card Q2): same fixtures as --screenshot, window stays open.
    let demo = match screenshot::parse_demo_args(&std::env::args().collect::<Vec<_>>()) {
        Ok(request) => request,
        Err(message) => {
            eprintln!("demo FAILED: {message}");
            std::process::exit(2);
        }
    };
    if let Some(request) = &demo
        && let Err(err) = screenshot::prepare_state(request.theme)
    {
        eprintln!("demo FAILED: cannot prepare the temp state: {err}");
        std::process::exit(1);
    }

    let selftest = std::env::args().any(|arg| arg == "--selftest");
    let chatsmoke = std::env::args().any(|arg| arg == "--chatsmoke");
    let sessionsmoke = std::env::args().any(|arg| arg == "--sessionsmoke");
    let logssmoke = std::env::args().any(|arg| arg == "--logssmoke");
    let cronsmoke = std::env::args().any(|arg| arg == "--cronsmoke");
    let kanbansmoke = std::env::args().any(|arg| arg == "--kanbansmoke");
    let settingssmoke = std::env::args().any(|arg| arg == "--settingssmoke");
    let analyticssmoke = std::env::args().any(|arg| arg == "--analyticssmoke");

    if selftest
        || chatsmoke
        || sessionsmoke
        || logssmoke
        || cronsmoke
        || kanbansmoke
        || settingssmoke
        || analyticssmoke
    {
        // Headless smokes: force the offscreen platform plugin unless the
        // caller already picked one. QApplication resolves this env when it
        // selects the platform plugin at startup.
        if std::env::var_os("QT_QPA_PLATFORM").is_none() {
            // SAFETY: single-threaded startup, before any Qt object exists;
            // edition-2024 simply marks this operation unsafe.
            unsafe { std::env::set_var("QT_QPA_PLATFORM", "offscreen") };
        }
        // Card T10: seed a fresh Omarchy state fixture (upstream schema +
        // real state layout) behind XDG_STATE_HOME so the offscreen replay
        // exercises the adapter path; the theme resolver reads it at load.
        if selftest {
            theme::seed_selftest_state();
        }
    }

    // QGuiApplication must exist before the engine is created.
    let mut qt_app = QGuiApplication::new();
    // Q-font: the theme's font family becomes the application default so plain
    // Text items (transcript, nav rail, tabs) inherit it, not only the Qt Quick
    // Controls that read `font.family` on the window. Set before the engine loads.
    if let Some(app) = qt_app.as_mut() {
        let mut app_font = QFont::default();
        app_font.set_family(&QString::from(theme::FONT_FAMILY));
        app.set_application_font(&app_font);
    }
    let mut engine = QQmlApplicationEngine::new();

    if let Some(engine) = engine.as_mut() {
        // load() instantiates the object tree synchronously; the bridge
        // object marks us ready from the root QML's Component.onCompleted.
        // Smokes load their DRIVER as the root (below); normal runs and
        // the shell selftest load main.qml.
        // Card-level: the capture root replaces main.qml / the smoke drivers.
        if screenshot.is_some() || demo.is_some() {
            engine.load(&QUrl::from(&screenshot_qml_url()));
        } else {
            engine.load(&QUrl::from(&qml_main_url(
                chatsmoke,
                sessionsmoke,
                logssmoke,
                cronsmoke,
                kanbansmoke,
                settingssmoke,
                analyticssmoke,
            )));
        }
    }

    if demo.is_some() {
        // Interactive: the window stays open until the user quits it. The
        // temp state is removed on exit (the demo never writes outside it).
        let code = qt_app.as_mut().map_or(1, |app| app.exec());
        screenshot::cleanup();
        std::process::exit(code);
    }

    if screenshot.is_some() {
        // Screenshot.qml owns the verdict: it grabs the window and calls
        // Qt.exit(0|1) (exec returns that code). The Rust-side watchdog only
        // covers a root that never loads or never renders.
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(25));
            eprintln!("screenshot FAILED: watchdog timeout — the page never rendered");
            std::process::exit(2);
        });
        let code = qt_app.as_mut().map_or(1, |app| app.exec());
        if code == 0 {
            screenshot::cleanup();
        }
        std::process::exit(code);
    }

    if analyticssmoke {
        // The fixture driver runs the REAL AnalyticsScreen page (the canned
        // snapshot is applied first); run the event loop until the
        // AnalyticsSmoke driver quits (verdict in the ANALYTICSSMOKE_*
        // statics). A plain thread watchdog covers a BROKEN page load
        // (SettingsSmoke precedent).
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(30));
            if !ANALYTICSSMOKE_DONE.load(Ordering::SeqCst) {
                eprintln!("analyticssmoke FAILED: watchdog timeout — the driver never finished");
                std::process::exit(2);
            }
        });
        if let Some(qt_app) = qt_app.as_mut() {
            qt_app.exec();
        }
        if !ANALYTICSSMOKE_DONE.load(Ordering::SeqCst) {
            eprintln!("analyticssmoke FAILED: the driver never finished");
            std::process::exit(1);
        }
        println!(
            "{}",
            ANALYTICSSMOKE_REPORT
                .lock()
                .expect("analyticssmoke report poisoned")
        );
        if ANALYTICSSMOKE_FAILED.load(Ordering::SeqCst) {
            eprintln!("analyticssmoke FAILED: the fixture replay found regressions");
            std::process::exit(1);
        }
        println!("analyticssmoke ok: analytics bridge + fixture view + page pipeline green");
        return;
    }

    if kanbansmoke {
        // The fixture driver runs the REAL KanbanScreen page (the fixture
        // arms first, then the loader); run the event loop until the
        // KanbanSmoke driver quits (verdict in the KANBANSMOKE_* statics).
        // A plain thread watchdog covers a BROKEN page load (CronSmoke
        // precedent).
        // t_4379e8a5: 60 s, the live-log steps wait on real 2.5 s polls.
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(60));
            if !KANBANSMOKE_DONE.load(Ordering::SeqCst) {
                eprintln!("kanbansmoke FAILED: watchdog timeout — the driver never finished");
                std::process::exit(2);
            }
        });
        if let Some(qt_app) = qt_app.as_mut() {
            qt_app.exec();
        }
        if !KANBANSMOKE_DONE.load(Ordering::SeqCst) {
            eprintln!("kanbansmoke FAILED: the driver never finished");
            std::process::exit(1);
        }
        println!(
            "{}",
            KANBANSMOKE_REPORT
                .lock()
                .expect("kanbansmoke report poisoned")
        );
        if KANBANSMOKE_FAILED.load(Ordering::SeqCst) {
            eprintln!("kanbansmoke FAILED: the fixture replay found regressions");
            std::process::exit(1);
        }
        println!("kanbansmoke ok: kanban bridge + fixture engine + tail coordinator green");
        return;
    }

    if settingssmoke {
        // The pure, Qt-free registry table runs FIRST (settings_smoke.rs);
        // a failure here is a logic bug, not a UI regression, and fails
        // fast before the offscreen Qt pipeline even spins up.
        let (table_lines, table_failures) = settings_smoke::run_all();
        for line in &table_lines {
            println!("{line}");
        }
        if table_failures > 0 {
            eprintln!("settingssmoke FAILED: the pure check table found regressions");
            std::process::exit(1);
        }
        // The fixture driver runs the REAL SettingsScreen (section
        // registry) + ConfigScreen page (the config fixture arms first,
        // then the loader); run the event loop until the SettingsSmoke
        // driver quits (verdict in the SETTINGSMOKE_* statics). A plain
        // thread watchdog covers a BROKEN page load (KanbanSmoke
        // precedent).
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(30));
            if !SETTINGSMOKE_DONE.load(Ordering::SeqCst) {
                eprintln!("settingssmoke FAILED: watchdog timeout — the driver never finished");
                std::process::exit(2);
            }
        });
        if let Some(qt_app) = qt_app.as_mut() {
            qt_app.exec();
        }
        if !SETTINGSMOKE_DONE.load(Ordering::SeqCst) {
            eprintln!("settingssmoke FAILED: the driver never finished");
            std::process::exit(1);
        }
        println!(
            "{}",
            SETTINGSMOKE_REPORT
                .lock()
                .expect("settingsmoke report poisoned")
        );
        if SETTINGSMOKE_FAILED.load(Ordering::SeqCst) {
            eprintln!("settingssmoke FAILED: the fixture replay found regressions");
            std::process::exit(1);
        }
        println!("settingssmoke ok: settings shell + config section fixture pipeline green");
        return;
    }

    if cronsmoke {
        // The fixture driver runs the REAL CronScreen page (the fixture
        // arms first, then the loader); run the event loop until the
        // CronSmoke driver quits (verdict in the CRONSMOKE_* statics). A
        // plain thread watchdog covers a BROKEN page load (LogsSmoke
        // precedent).
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(30));
            if !CRONSMOKE_DONE.load(Ordering::SeqCst) {
                eprintln!("cronsmoke FAILED: watchdog timeout — the driver never finished");
                std::process::exit(2);
            }
        });
        if let Some(qt_app) = qt_app.as_mut() {
            qt_app.exec();
        }
        if !CRONSMOKE_DONE.load(Ordering::SeqCst) {
            eprintln!("cronsmoke FAILED: the driver never finished");
            std::process::exit(1);
        }
        println!(
            "{}",
            CRONSMOKE_REPORT.lock().expect("cronsmoke report poisoned")
        );
        if CRONSMOKE_FAILED.load(Ordering::SeqCst) {
            eprintln!("cronsmoke FAILED: the fixture replay found regressions");
            std::process::exit(1);
        }
        println!("cronsmoke ok: cron bridge + fixture engine + page pipeline green");
        return;
    }

    if logssmoke {
        // The fixture driver runs the REAL LogsScreen page (the fixture
        // arms first, then the loader); run the event loop until the
        // LogsSmoke driver quits (verdict in the LOGSSMOKE_* statics). A
        // plain thread watchdog covers a BROKEN page load (SessionsSmoke
        // precedent).
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(30));
            if !LOGSSMOKE_DONE.load(Ordering::SeqCst) {
                eprintln!("logssmoke FAILED: watchdog timeout — the driver never finished");
                std::process::exit(2);
            }
        });
        if let Some(qt_app) = qt_app.as_mut() {
            qt_app.exec();
        }
        if !LOGSSMOKE_DONE.load(Ordering::SeqCst) {
            eprintln!("logssmoke FAILED: the driver never finished");
            std::process::exit(1);
        }
        println!(
            "{}",
            LOGSSMOKE_REPORT.lock().expect("logssmoke report poisoned")
        );
        if LOGSSMOKE_FAILED.load(Ordering::SeqCst) {
            eprintln!("logssmoke FAILED: the fixture replay found regressions");
            std::process::exit(1);
        }
        println!("logssmoke ok: logs bridge + fixture engine + page poll pipeline green");
        return;
    }

    if sessionsmoke {
        // The fixture driver needs the sessions + chat engines + pumps
        // alive; run the event loop until the SessionsSmoke driver quits
        // (verdict in the SESSIONSMOKE_* statics). A plain thread watchdog
        // covers a BROKEN page load (ChatSmoke precedent).
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(30));
            if !SESSIONSMOKE_DONE.load(Ordering::SeqCst) {
                eprintln!("sessionsmoke FAILED: watchdog timeout — the driver never finished");
                std::process::exit(2);
            }
        });
        if let Some(qt_app) = qt_app.as_mut() {
            qt_app.exec();
        }
        if !SESSIONSMOKE_DONE.load(Ordering::SeqCst) {
            eprintln!("sessionsmoke FAILED: the driver never finished");
            std::process::exit(1);
        }
        println!(
            "{}",
            SESSIONSMOKE_REPORT
                .lock()
                .expect("sessionsmoke report poisoned")
        );
        if SESSIONSMOKE_FAILED.load(Ordering::SeqCst) {
            eprintln!("sessionsmoke FAILED: the fixture replay found regressions");
            std::process::exit(1);
        }
        println!("sessionsmoke ok: sessions bridge + fixture engine pipeline green");
        return;
    }

    if chatsmoke {
        // The fixture driver needs the engine task + pump alive; run the
        // event loop until the ChatSmoke driver quits (verdict in the
        // CHATSMOKE_* statics). A plain thread watchdog covers a BROKEN
        // page load — no QML timer exists then to fail us (selftest uses
        // the QML watchdog inside main.qml; the driver root is different).
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(30));
            if !CHATSMOKE_DONE.load(Ordering::SeqCst) {
                eprintln!("chatsmoke FAILED: watchdog timeout — the driver never finished");
                std::process::exit(2);
            }
        });
        if let Some(qt_app) = qt_app.as_mut() {
            qt_app.exec();
        }
        if !CHATSMOKE_DONE.load(Ordering::SeqCst) {
            eprintln!("chatsmoke FAILED: the driver never finished");
            std::process::exit(1);
        }
        println!(
            "{}",
            CHATSMOKE_REPORT.lock().expect("chatsmoke report poisoned")
        );
        if CHATSMOKE_FAILED.load(Ordering::SeqCst) {
            eprintln!("chatsmoke FAILED: the fixture replay found regressions");
            std::process::exit(1);
        }
        println!("chatsmoke ok: chat bridge + fixture engine pipeline green");
        return;
    }

    if selftest {
        if !QML_READY.load(Ordering::SeqCst) {
            eprintln!(
                "selftest FAILED: engine load of {} did not produce the root object",
                qml_main_url(false, false, false, false, false, false, false)
            );
            std::process::exit(1);
        }

        // Run the event loop until the T6 replay driver answers its verdict
        // with Qt.quit() (watchdog-capped in main.qml); the Selftest.qml
        // driver exercises the REAL dispatch through the shell bridge.
        if let Some(qt_app) = qt_app.as_mut() {
            qt_app.exec();
        }

        if !SELFTEST_DONE.load(Ordering::SeqCst) {
            eprintln!("selftest FAILED: the replay driver never finished");
            std::process::exit(1);
        }
        println!(
            "{}",
            SELFTEST_REPORT.lock().expect("selftest report poisoned")
        );
        // What offscreen cannot simulate (asserted at bridge level only):
        // real OS key delivery / IME / layout variants, focus-ring
        // rendering, transition animation, and a real quit() teardown.
        if SELFTEST_FAILED.load(Ordering::SeqCst) {
            eprintln!("selftest FAILED: the shell replay found regressions");
            std::process::exit(1);
        }
        println!("selftest ok: shell, palette and shortcut replay green");
        return;
    }

    if let Some(qt_app) = qt_app.as_mut() {
        qt_app.exec();
    }
}
