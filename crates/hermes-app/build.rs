//! Build script for hermes-app.
//!
//! Pure-cargo build (no CMake) following the cxx-qt `cargo_without_cmake`
//! pattern: every file with a `#[cxx_qt::bridge]` is listed here, and the QML
//! module is registered exactly like Qt's `qt_add_qml_module`.
//!
//! Qt discovery happens through `qmake` (env `QMAKE`, else `qmake` on PATH —
//! already true for Fedora's distro Qt); moc/rcc live under
//! `/usr/lib64/qt6/libexec` and are located via the qmake query. Quirks are
//! recorded in `docs/protocol-notes.md` (build-env section).

use cxx_qt_build::{CxxQtBuilder, QmlModule};

fn main() {
    let builder = CxxQtBuilder::new_qml_module(
        QmlModule::new("click.mmb2.hermarchy")
            .qml_file("qml/main.qml")
            .qml_files([
                "qml/ConnectScreen.qml",
                // Q2 themed control set (H* wrappers over QtQuick.Templates)
                "qml/HButton.qml",
                "qml/HToolButton.qml",
                "qml/HTextField.qml",
                "qml/HTextArea.qml",
                "qml/HComboBox.qml",
                "qml/HCheckBox.qml",
                "qml/HSwitch.qml",
                "qml/HScrollBar.qml",
                "qml/HScrollView.qml",
                "qml/SmoothWheelHandler.qml",
                "qml/HChoiceRow.qml",
                "qml/HGroupBox.qml",
                "qml/HPopup.qml",
                "qml/HDialog.qml",
                "qml/HDrawer.qml",
                "qml/HMenu.qml",
                "qml/HMenuItem.qml",
                "qml/LoadingState.qml",
                "qml/ErrorState.qml",
                "qml/EmptyState.qml",
                // Card T6 shell:
                "qml/NavRail.qml",
                "qml/Palette.qml",
                // Card Q6 session switcher (Ctrl+K):
                "qml/SessionSwitcher.qml",
                "qml/Selftest.qml",
                // Card T8 chat:
                "qml/ChatScreen.qml",
                // Card t_3db2cca7 composer (key policy; ChatScreen + chatsmoke):
                "qml/ChatComposer.qml",
                // Live turn indicator ("Thinking…" / "Running <tool>…") above the transcript:
                "qml/ThinkingIndicator.qml",
                "qml/ChatSmoke.qml",
                // Card Q5 transcript view (shared by ChatScreen + chatsmoke):
                "qml/ChatTranscript.qml",
                "qml/ChatRow.qml",
                // Card Q10 inline approval / clarify blocks above the composer:
                "qml/ChatPromptList.qml",
                "qml/ChatPromptBlock.qml",
                // Card Q11 slash-command popup above the composer:
                "qml/SlashPopup.qml",
                "qml/ChatPicker.qml",
                // Card E1.3 processes panel:
                "qml/ProcessesPanel.qml",
                // Card E1.2 sessions:
                "qml/SessionsScreen.qml",
                "qml/SessionsSmoke.qml",
                // Card E1.4 logs:
                "qml/LogsScreen.qml",
                "qml/LogsSmoke.qml",
                // Card E2.2 cron:
                "qml/CronScreen.qml",
                "qml/CronSmoke.qml",
                // Card E2.4 kanban:
                "qml/KanbanScreen.qml",
                "qml/KanbanSmoke.qml",
                // Card E2.5 kanban task detail (the drill-in page):
                "qml/KanbanTaskDetail.qml",
                "qml/KanbanWheelScroll.qml",
                // t_d9c20e3c: read-only live view of a kanban worker session
                "qml/WorkerWatch.qml",
                // t_4379e8a5: the maximized live worker log over the kanban page
                "qml/KanbanLogView.qml",
                // Card E4.3 analytics screen + smoke driver:
                "qml/AnalyticsScreen.qml",
                "qml/AnalyticsSmoke.qml",
                // Card E4.4 per-model usage table (inside the analytics screen):
                "qml/AnalyticsModelsTable.qml",
                // Card E3.4 settings shell + config section:
                "qml/settings/SettingsScreen.qml",
                "qml/settings/config.qml",
                // Card E3.6 model section:
                "qml/settings/model.qml",
                // Card E3.7 toolsets section (list + detail page):
                "qml/settings/toolsets.qml",
                "qml/settings/toolsets_detail.qml",
                // Card E3.8 providers + credentials section:
                "qml/settings/providers.qml",
                // Card E3.9 skills section:
                "qml/settings/skills.qml",
                // Card E3.10 plugins section:
                "qml/settings/plugins.qml",
                // Mobile #419 MCP servers section (t_48ed3eb9):
                "qml/settings/mcp.qml",
                // Card E3.5 keys section:
                "qml/settings/keys.qml",
                // Card Q8 desktop notifications (app-local switch, last row):
                "qml/settings/desktop.qml",
                "qml/settings/kanban.qml",
                "qml/SettingsSmoke.qml",
                "qml/Screenshot.qml",
            ]),
    )
    // NOTE: bridge files must stay in ONE directory (cxx-qt-build 0.10 /
    // QTBUG-93443 panic on multiple rust_files dirs); the omarchy adapter
    // submodule lives in src/theme/ as a plain (bridge-free) module.
    .files([
        "src/qobjects.rs",
        "src/shell.rs",
        "src/theme.rs",
        "src/chat_bridge.rs",
        "src/sessions_bridge.rs",
        "src/logs_bridge.rs",
        "src/analytics_bridge.rs",
        "src/cron_bridge.rs",
        "src/kanban_bridge.rs",
        "src/worker_bridge.rs",
        "src/settings_bridge.rs",
        "src/config_bridge.rs",
        "src/model_bridge.rs",
        "src/toolsets_bridge.rs",
        "src/providers_bridge.rs",
        "src/keys_bridge.rs",
        "src/skills_bridge.rs",
        "src/plugins_bridge.rs",
        "src/mcp_bridge.rs",
        // Card Q8c: raise shim for notification clicks (QWindow::raise).
        "src/window_alert.rs",
    ]);
    // Card Q8c: the C++ shim behind the notification click raise. cc_builder is
    // unsafe (it hands out the cc::Build); the closure only adds the shim.
    unsafe {
        builder
            .cc_builder(|cc| {
                cc.file("src/window_alert.cpp");
                cc.include("src");
            })
            .build();
    }
}
