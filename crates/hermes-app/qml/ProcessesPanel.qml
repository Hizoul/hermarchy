// Card E1.3 — the chat-attached processes panel (mobile
// ChatProcessesDelegate + SubagentInspectionSheet port). ChatScreen hosts it
// in a right-anchored Drawer; the offscreen smoke instantiates it directly.
// The data rides the panel's OWN parallel Chat-bridge arrays (procIds/…;
// locked architecture — never the transcript row vectors). QML is dumb:
// bindings, the expand toggle and the kill confirm only; every
// color/font/spacing is a Theme token. Controls are Tab-navigable; new chat
// actions carry NO shortcut-registry entries (T6/T8 rule).
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

import click.mmb2.hermarchy 1.0

Item {
    id: panel

    // Exposed for ChatScreen + the smoke (the row data lives in `chat`).
    readonly property int rowsCount: rows.count
    property int expandedIndex: -1
    readonly property string expandedTail: expandedIndex >= 0
          && expandedIndex < chat.procTails.length
        ? chat.procTails[expandedIndex]
        : ""

    // Container sizes are literals-by-precedent (NavRail's width 108); the
    // token rule binds colors/fonts/spacing.
    implicitWidth: 380
    implicitHeight: body.height

    // Triggers (locked architecture: explicit + event-driven only — no
    // re-list cadence; protocol-notes E1.3).
    onVisibleChanged: if (visible) chat.refreshProcesses()
    // Everything shares ONE notify (chat_changed): a bound mirror turns the
    // storedId value-change into a re-list trigger.
    property string boundStoredId: chat.storedId
    onBoundStoredIdChanged: {
        if (panel.visible)
            chat.refreshProcesses()
    }
    // Re-lists can reorder rows: a stale expand index must not point at
    // another row.
    Connections {
        target: chat
        function onChatChanged() {
            if (panel.expandedIndex >= chat.procIds.length)
                panel.expandedIndex = -1
        }
    }

    // Visible flips standalone (the smoke); the Drawer host listens to
    // `closed` instead of re-bounding `visible` (no loop).
    signal closed()
    function requestClose() {
        panel.visible = false
        panel.closed()
    }
    HDialog {
        id: killDialog
        modal: true
        title: qsTr("Kill process?")
        property string targetId
        property string targetTitle
        function openFor(id, title) {
            killDialog.targetId = id
            killDialog.targetTitle = title
            killDialog.open()
        }
        Label {
            text: qsTr("Stop \"%1\"? This cannot be undone.").arg(killDialog.targetTitle)
            wrapMode: Label.Wrap
            font.pixelSize: Theme.fontDefault
            color: Theme.colorText
        }
        footer: DialogButtonBox {
            HButton {
                text: qsTr("Cancel")
                flat: true
                activeFocusOnTab: true
                onClicked: killDialog.reject()
            }
            HButton {
                text: qsTr("Kill")
                activeFocusOnTab: true
                onClicked: killDialog.accept()
            }
        }
        onAccepted: chat.killProcess(killDialog.targetId)
    }

    Column {
        id: body
        width: parent.width
        spacing: Theme.spaceSm

        // ── header: title + close (mobile sheet header) ──
        RowLayout {
            width: parent.width
            spacing: Theme.spaceSm
            Label {
                Layout.fillWidth: true
                text: qsTr("Background processes")
                font.pixelSize: Theme.fontHeading
                font.bold: true
                color: Theme.colorText
            }
            HToolButton {
                text: qsTr("Close")
                activeFocusOnTab: true
                onClicked: panel.requestClose()
            }
        }

        Label {
            visible: chat.procIds.length === 0
            text: qsTr("No background processes.")
            color: Theme.colorTextDim
            font.pixelSize: Theme.fontDefault
        }

        // ── rows: click toggles the expanded output_tail view ──
        Repeater {
            id: rows
            model: chat.procIds.length

            delegate: Column {
                id: row
                required property int index
                readonly property string procTitle: chat.procTitles[index]
                readonly property string procStatus: chat.procStatuses[index]
                readonly property bool exited: procStatus === "exited"
                readonly property bool scoped: chat.procScoped[index] === "1"
                readonly property bool expanded: panel.expandedIndex === row.index
                readonly property string rowId: chat.procIds[index]

                width: parent.width
                spacing: Theme.spaceXs

                RowLayout {
                    width: row.width
                    spacing: Theme.spaceXs

                    // The row header toggles the expanded tail (mobile card
                    // tap parity); text content by Tab-visible Button.
                    HButton {
                        id: head
                        Layout.fillWidth: true
                        flat: true
                        hoverEnabled: true
                        activeFocusOnTab: true

                        contentItem: ColumnLayout {
                            spacing: Theme.spaceXs
                            RowLayout {
                                Layout.fillWidth: true
                                spacing: Theme.spaceXs
                                Label {
                                    Layout.fillWidth: true
                                    text: row.procTitle
                                    elide: Text.ElideRight
                                    font.pixelSize: Theme.fontDefault
                                    font.bold: true
                                    color: Theme.colorText
                                }
                                // Status chip: running / exited (+ exit code
                                // rides the detail line).
                                Label {
                                    text: row.exited ? qsTr("exited") : qsTr("running")
                                    color: row.exited
                                           ? Theme.colorOnInfo
                                           : Theme.colorOnSuccess
                                    font.pixelSize: Theme.fontSmall
                                    leftPadding: Theme.spaceXs
                                    rightPadding: Theme.spaceXs
                                    background: Rectangle {
                                        radius: Theme.radiusSm
                                        color: row.exited
                                               ? Theme.colorInfoContainer
                                               : Theme.colorSuccessContainer
                                    }
                                }
                            }
                            Label {
                                visible: chat.procDetails[row.index].length > 0
                                text: chat.procDetails[row.index]
                                elide: Text.ElideRight
                                font.pixelSize: Theme.fontSmall
                                color: Theme.colorTextDim
                            }
                            Label {
                                visible: row.scoped
                                text: qsTr("possibly-forgotten long-lived process")
                                color: Theme.colorOnWarning
                                font.pixelSize: Theme.fontSmall
                                leftPadding: Theme.spaceXs
                                rightPadding: Theme.spaceXs
                                background: Rectangle {
                                    radius: Theme.radiusSm
                                    color: Theme.colorWarningContainer
                                }
                            }
                        }
                        background: Rectangle {
                            radius: Theme.radiusMd
                            color: head.hovered
                                   || head.activeFocus ? Theme.colorSurfaceHover
                                                       : Theme.colorSurface
                            border.width: 1
                            border.color: Theme.colorBorder
                        }
                        leftPadding: Theme.spaceSm
                        rightPadding: Theme.spaceSm
                        topPadding: Theme.spaceSm
                        bottomPadding: Theme.spaceSm
                        onClicked: panel.expandedIndex =
                                   row.expanded ? -1 : row.index
                    }

                    HToolButton {
                        text: qsTr("Kill")
                        activeFocusOnTab: true
                        onClicked: killDialog.openFor(row.rowId, row.procTitle)
                    }
                }

                // The expanded output_tail (last 4000 chars) — monospace log
                // box (mobile SubagentTranscript parity), height-capped.
                Rectangle {
                    visible: row.expanded
                             && chat.procTails[row.index].length > 0
                    width: row.width
                    height: Math.min(
                        tailFlick.contentHeight + 2 * Theme.spaceSm,
                        Theme.spaceLg * 16)
                    color: Theme.colorBackground
                    border.width: 1
                    border.color: Theme.colorBorder
                    radius: Theme.radiusSm
                    clip: true

                    Flickable {
                        SmoothWheelHandler { flickable: tailFlick }
                        id: tailFlick
                        anchors.fill: parent
                        anchors.margins: Theme.spaceSm
                        contentWidth: width
                        contentHeight: tailText.implicitHeight
                        clip: true

                        Text {
                            id: tailText
                            width: tailFlick.width
                            text: chat.procTails[row.index]
                            font.family: Theme.fontMonoFamily
                            font.pixelSize: Theme.fontSmall
                            color: Theme.colorText
                            textFormat: Text.PlainText
                            wrapMode: Text.Wrap
                        }
                    }
                }
            }
        }

        // ── footer: stop-all = the /stop parity action ──
        HButton {
            text: qsTr("Stop all")
            enabled: chat.procRunningCount > 0
            activeFocusOnTab: true
            onClicked: chat.stopAllProcesses()
        }
    }
}