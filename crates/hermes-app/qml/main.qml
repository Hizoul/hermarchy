// Root window for the T2 smoke shell, extended by card T7: hosts the
// connect screen and the engine event pump. QML stays dumb: displayed state
// comes from the Rust `App` bridge object. Colors are the platform palette
// for now; theme tokens replace them when card T10 lands (no color literals,
// AGENTS.md).
import QtQuick
import QtQuick.Controls

import com.m57.rustyhermes 1.0

ApplicationWindow {
    id: root
    visible: true
    height: 600
    width: 720
    title: qsTr("rusty-hermes desktop")

    // The Rust-owned root object; marks the --selftest smoke ready.
    App {
        id: app
        Component.onCompleted: app.markQmlReady()
    }

    // Engine results arrive on an mpsc channel; the pump applies them to the
    // Rust properties on the GUI thread (all Qt mutations stay on this
    // thread — cxx-qt requires the owning thread).
    Timer {
        interval: 33
        running: true
        repeat: true
        onTriggered: app.pumpEvents()
    }

    ConnectScreen {
        anchors.fill: parent
    }
}