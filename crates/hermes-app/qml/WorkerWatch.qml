// t_d9c20e3c: the read-only live view of a kanban worker's session. The
// transcript is the chat renderer (ChatTranscript, readOnly) fed by the
// WorkerView bridge, which polls session.events.since about once a second
// while this panel is visible and stops when it closes. There is no
// composer: the viewer sends no prompt, steer, redirect or interrupt and
// answers no approval or clarify prompt. Open and close come from the
// registry (kanban.worker_open / kanban.worker_close), routed by KanbanScreen.
// Colors, fonts and spacing come from the Theme singleton only.
import QtQuick
import QtQuick.Layouts

import click.mmb2.hermarchy 1.0

Rectangle {
    id: root

    // The WorkerView bridge object.
    required property var worker

    signal closeRequested()

    color: Theme.colorBackground
    visible: worker.watching

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: Theme.spaceMd
        spacing: Theme.spaceSm

        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.spaceSm

            Text {
                text: qsTr("Worker session")
                color: Theme.colorText
                font.pixelSize: Theme.fontHeading
            }
            Text {
                Layout.fillWidth: true
                text: root.worker.sessionId
                color: Theme.colorTextDim
                font.family: Theme.fontMonoFamily
                font.pixelSize: Theme.fontSmall
                elide: Text.ElideMiddle
            }
            Text {
                text: root.worker.status
                color: root.worker.status.indexOf("Error") === 0 ? Theme.colorError : Theme.colorTextDim
                font.pixelSize: Theme.fontSmall
            }
            HButton {
                text: qsTr("Close")
                activeFocusOnTab: true
                onClicked: root.closeRequested()
            }
        }

        // The read-only banner: always visible while watching.
        Rectangle {
            id: banner
            Layout.fillWidth: true
            implicitHeight: bannerText.implicitHeight + Theme.spaceXs * 2
            color: Theme.colorSurface
            border.color: Theme.colorBorder
            border.width: 1

            Text {
                id: bannerText
                anchors.left: parent.left
                anchors.leftMargin: Theme.spaceSm
                anchors.verticalCenter: parent.verticalCenter
                text: qsTr("Watching worker, read-only")
                color: Theme.colorTextDim
                font.pixelSize: Theme.fontSmall
            }
        }

        ChatTranscript {
            id: transcript
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            chat: root.worker
            readOnly: true
        }
    }

    // Pumps the bridge's newest snapshot onto the rows (main thread).
    Timer {
        interval: 250
        repeat: true
        running: root.visible
        onTriggered: root.worker.pumpWorker()
    }
}
