//! E3.4 Settings bridge — the QObject wiring the settings shell engine
//! (section list + active section) into QML. Split mirrors T8/E1.2/E1.4:
//! ALL logic lives in the Qt-free [`crate::settings`] engine; this file
//! only binds state onto Qt properties and forwards the one GUI command
//! (`setActiveSection`). No tokio sidecar here — the shell itself does no
//! REST/WS traffic (each section's own bridge, e.g. `config_bridge.rs`,
//! owns that).
//!
//! The two-pane `SettingsScreen.qml` reads BOTH the section list
//! (`sectionIds`/`sectionLabels`) and the active page path (`sectionPage`,
//! a full `qrc:/...` URL for its `Loader.source`) from this bridge — no
//! QML file hardcodes a per-section page name (locked architecture).

use core::pin::Pin;
use cxx_qt::CxxQtType;
use cxx_qt_lib::{QString, QStringList};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::settings::SettingsState;
use crate::settings_sections;

/// Settingsmoke verdict statics — consumed by main.rs after the event loop
/// exits (SESSIONSMOKE_*/LOGSSMOKE_* pattern). No secrets ever ride here.
pub static SETTINGSMOKE_DONE: AtomicBool = AtomicBool::new(false);
pub static SETTINGSMOKE_FAILED: AtomicBool = AtomicBool::new(false);
pub static SETTINGSMOKE_REPORT: Mutex<String> = Mutex::new(String::new());

/// qrc module URI (must match `build.rs`'s `QmlModule::new` + `main.rs`'s
/// `QML_MODULE_URI`) — duplicated here deliberately: a `pub const` export
/// from `main.rs` would need `main.rs` to be a library target, which the
/// `cargo_without_cmake` bin-only layout does not have (traced, T2).
const QML_MODULE_URI: &str = "click.mmb2.hermarchy";

/// The bridge definition for the settings shell QObject.
#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        /// A Qt Core UTF-16 string.
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qstringlist.h");
        /// A Qt Core list of strings (the section list into QML).
        type QStringList = cxx_qt_lib::QStringList;
    }

    extern "RustQt" {
        /// Settings shell state (card E3.4): the section registry mirror +
        /// which section is active.
        #[qobject]
        #[qml_element]
        #[qproperty(QStringList, section_ids, cxx_name = "sectionIds", READ, NOTIFY = settings_changed)]
        #[qproperty(
            QStringList,
            section_labels,
            cxx_name = "sectionLabels",
            READ,
            NOTIFY = settings_changed
        )]
        #[qproperty(
            QString,
            active_section,
            cxx_name = "activeSection",
            READ,
            NOTIFY = settings_changed
        )]
        /// Full `qrc:/...` URL of the active section's page — the
        /// `SettingsScreen.qml` Loader binds `source` to this directly.
        #[qproperty(QString, section_page, cxx_name = "sectionPage", READ, NOTIFY = settings_changed)]
        // ── settingssmoke mode (the offscreen driver attaches on it) ──
        #[qproperty(bool, settingsmoke, READ, NOTIFY = settings_changed)]
        type Settings = super::SettingsRust;

        /// Shared property-change notification for every property above.
        #[qsignal]
        #[cxx_name = "settingsChanged"]
        fn settings_changed(self: Pin<&mut Self>);

        /// The settingssmoke driver wrote its verdict; QML forwards this
        /// to `Qt.quit()` so main.rs can consume the `SETTINGSMOKE_*`
        /// statics.
        #[qsignal]
        #[cxx_name = "settingsmokeFinish"]
        fn settingsmoke_finish(self: Pin<&mut Self>);

        /// Select a section by id (rail/list click); unknown ids are
        /// rejected and leave the state untouched.
        #[qinvokable]
        #[cxx_name = "setActiveSection"]
        fn set_active_section(self: Pin<&mut Self>, id: &QString);

        /// Settingsmoke driver's verdict (SettingsSmoke.qml; never called
        /// in normal runs). First call wins — a late watchdog cannot
        /// overwrite.
        #[qinvokable]
        #[cxx_name = "finishSettingsmoke"]
        fn finish_settingsmoke(self: Pin<&mut Self>, failed: bool, report: &QString);
    }
}

/// Rust state behind the `Settings` QObject. Property fields ARE the
/// storage.
pub struct SettingsRust {
    section_ids: QStringList,
    section_labels: QStringList,
    active_section: QString,
    section_page: QString,
    settingsmoke: bool,
    state: SettingsState,
}

impl Default for SettingsRust {
    fn default() -> Self {
        let state = SettingsState::default();
        Self {
            section_ids: qsl(settings_sections::sections().iter().map(|s| s.id)),
            section_labels: qsl(settings_sections::sections().iter().map(|s| s.label)),
            active_section: QString::from(state.active_section()),
            section_page: QString::from(page_url(state.active().qml_path).as_str()),
            settingsmoke: std::env::args().any(|arg| arg == "--settingssmoke"),
            state,
        }
    }
}

/// Compose the full qrc URL for a section's qml_path (mirrors main.rs's
/// `qml_main_url` composition: module URI dots become path segments).
fn page_url(qml_path: &str) -> String {
    format!(
        "qrc:/qt/qml/{}/{qml_path}",
        QML_MODULE_URI.replace('.', "/")
    )
}

fn qsl(items: impl IntoIterator<Item = &'static str>) -> QStringList {
    items.into_iter().map(QString::from).collect()
}

impl qobject::Settings {
    pub fn set_active_section(mut self: Pin<&mut Self>, id: &QString) {
        let id = id.to_string();
        let changed = self
            .as_mut()
            .rust_set(|rust| rust.state.set_active_section(&id));
        if !changed {
            return;
        }
        self.as_mut().rust_set(|rust| {
            rust.active_section = QString::from(rust.state.active_section());
            rust.section_page = QString::from(page_url(rust.state.active().qml_path).as_str());
        });
        self.as_mut().settings_changed();
    }

    pub fn finish_settingsmoke(mut self: Pin<&mut Self>, failed: bool, report: &QString) {
        // First verdict wins (selftest/sessionsmoke/logssmoke precedent).
        if SETTINGSMOKE_DONE.swap(true, Ordering::SeqCst) {
            return;
        }
        *SETTINGSMOKE_REPORT
            .lock()
            .expect("settingsmoke report poisoned") = report.to_string();
        SETTINGSMOKE_FAILED.store(failed, Ordering::SeqCst);
        self.as_mut().settingsmoke_finish();
    }

    /// Mutate the Rust state through the pinned wrapper in one borrow,
    /// returning whatever the closure returns (chat_bridge.rs rust_set
    /// shape, generalized to a return value for the changed-flag here).
    fn rust_set<T>(mut self: Pin<&mut Self>, f: impl FnOnce(&mut SettingsRust) -> T) -> T {
        f(self.as_mut().rust_mut().get_mut())
    }
}
