// Card Q8 desktop section: the app-local "Desktop notifications" switch.
// The setting lives in this app's window.json (Rust-owned, persisted by the
// shell bridge), NOT in the Hermes gateway config. QML binds and forwards
// only; the notification decision itself is in Rust (notify.rs).
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

import click.mmb2.hermarchy 1.0

Item {
    id: root

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: Theme.spaceMd
        spacing: Theme.spaceSm

        Label {
            text: qsTr("Desktop")
            font.bold: true
            font.pixelSize: Theme.fontHeading
            color: Theme.colorText
        }

        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.spaceMd

            ColumnLayout {
                Layout.fillWidth: true
                spacing: Theme.spaceXs

                Label {
                    text: qsTr("Desktop notifications")
                    font.pixelSize: Theme.fontDefault
                    color: Theme.colorText
                }

                Label {
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    text: qsTr("App-local setting, saved in this app's window.json. It is not part of the Hermes gateway configuration. While the window is not active, a finished or failed chat turn and a kanban task that needs input show a desktop notification.")
                    font.pixelSize: Theme.fontSmall
                    color: Theme.colorTextDim
                }
            }

            HSwitch {
                checked: shell.desktopNotifications
                activeFocusOnTab: true
                onToggled: shell.setDesktopNotifications(checked)
            }
        }

        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.spaceMd

            ColumnLayout {
                Layout.fillWidth: true
                spacing: Theme.spaceXs

                Label {
                    text: qsTr("Kanban alerts")
                    font.pixelSize: Theme.fontDefault
                    color: Theme.colorText
                }

                Label {
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    text: qsTr("App-local setting. While the window is not active, a kanban task that finishes or needs input shows a desktop notification. Turn it off to silence only kanban alerts; chat notices are unaffected.")
                    font.pixelSize: Theme.fontSmall
                    color: Theme.colorTextDim
                }
            }

            HSwitch {
                checked: shell.kanbanAlerts
                activeFocusOnTab: true
                onToggled: shell.setKanbanAlerts(checked)
            }
        }

        Item { Layout.fillHeight: true }
    }
}
