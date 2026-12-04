// Card t_dbe4f8c9 kanban section: the "Open Inbox instead of the last board"
// switch. The setting lives in this app's window.json (Rust-owned, persisted by
// the Kanban bridge), NOT in the Hermes gateway config. QML binds and forwards
// only; the launch rule itself is in Rust (kanban_prefs::launch_view).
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
            text: qsTr("Kanban")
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
                    text: qsTr("Open Inbox instead of the last board")
                    font.pixelSize: Theme.fontDefault
                    color: Theme.colorText
                }

                Label {
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    text: qsTr("App-local setting, saved in this app's window.json. Off (the default): Kanban reopens the board you switched to last. If that board is archived, hidden, or no board was remembered yet, it opens the Inbox. On: Kanban always opens the Inbox.")
                    font.pixelSize: Theme.fontSmall
                    color: Theme.colorTextDim
                }
            }

            HSwitch {
                checked: kanban.openInboxOnLaunch
                activeFocusOnTab: true
                onToggled: kanban.setOpenInboxOnLaunch(checked)
            }
        }

        Item { Layout.fillHeight: true }
    }
}
