// Root window for the T2 smoke shell. QML stays dumb: displayed state comes
// from the Rust `App` bridge object. Colors are the platform palette for now;
// theme tokens replace them when card T10 lands (no color literals, AGENTS.md).
import QtQuick
import QtQuick.Controls

import com.m57.rustyhermes 1.0

ApplicationWindow {
    id: root
    visible: true
    height: 480
    width: 640
    title: qsTr("rusty-hermes desktop")

    // The Rust-owned root object; marks the --selftest smoke ready.
    App {
        id: app
        Component.onCompleted: app.markQmlReady()
    }

    Column {
        anchors.fill: parent

        Label {
            text: qsTr("rusty-hermes desktop")
        }

        Label {
            text: qsTr("appVersion: %1").arg(app.appVersion)
        }
    }
}