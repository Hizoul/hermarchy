// Card T6 command palette (the user's hard requirement): `?` opens a
// searchable overlay — typing filters, arrows move, Enter runs, Esc closes.
// Every interaction routes through shell.handleKey via the main.qml key
// sink; this file renders registry-driven state only (shell.paletteIds/
// Labels/Sequences rows, the Rust-owned shell.paletteQuery buffer and the
// shell.paletteIndex selection). No TextField: the query is a rendered
// buffer — caret/IME/paste are documented offscreen limits (T6 notes).
import QtQuick

import click.mmb2.hermarchy 1.0

Item {
    id: palette
    anchors.fill: parent

    visible: shell.paletteOpen

    // Q12: the list scrolls when the window is short (800 px overflowed) and
    // keeps the selected row in view. Rows share one height, so the selected
    // row's span is index * rowHeight.
    readonly property int rowHeight: Theme.spaceLg * 2
    readonly property int rowCount: shell.paletteIds.length
    readonly property int headerHeight: Theme.spaceLg * 2
    readonly property int listMaxHeight: Math.max(
        rowHeight,
        palette.height - 2 * Theme.spaceLg - 2 * Theme.spaceSm
            - headerHeight - 1 - 2 * Theme.spaceXs)

    // Scrim: dims the UI and swallows clicks while the modal palette is
    // open; closing is keyboard-only in T6 (Esc, via the registry).
    Rectangle {
        anchors.fill: parent
        color: Theme.colorScrim
        MouseArea {
            anchors.fill: parent
            onClicked: (mouse) => mouse.accepted = true
        }
    }

    Rectangle {
        id: panel
        width: Math.min(parent.width - 2 * Theme.spaceLg, 480)
        x: (parent.width - width) / 2
        y: Theme.spaceLg
        radius: Theme.radiusMd
        color: Theme.colorSurface
        border.width: 1
        border.color: Theme.colorBorder
        height: content.height + 2 * Theme.spaceSm

        Column {
            id: content
            x: Theme.spaceSm
            y: Theme.spaceSm
            width: panel.width - 2 * Theme.spaceSm
            spacing: Theme.spaceXs

            // Query row (rendered Rust-owned buffer + hint while empty).
            Item {
                width: parent.width
                height: Theme.spaceLg * 2

                Text {
                    x: Theme.spaceSm
                    anchors.verticalCenter: parent.verticalCenter
                    width: parent.width - Theme.spaceMd
                    text: shell.paletteQuery
                    color: Theme.colorText
                    font.pixelSize: Theme.fontDefault
                }
                Text {
                    x: Theme.spaceSm
                    anchors.verticalCenter: parent.verticalCenter
                    width: parent.width - Theme.spaceMd
                    visible: shell.paletteQuery === ""
                    text: qsTr("Type to filter — arrows move, Enter runs, Esc closes")
                    color: Theme.colorTextDim
                    font.pixelSize: Theme.fontDefault
                    elide: Text.ElideRight
                }
            }

            Rectangle {
                width: parent.width
                height: 1
                color: Theme.colorBorder
            }

            ListView {
                SmoothWheelHandler { flickable: list }
                id: list
                width: parent.width
                height: Math.min(palette.rowCount * palette.rowHeight, palette.listMaxHeight)
                visible: palette.rowCount > 0
                clip: true
                interactive: true
                boundsBehavior: Flickable.StopAtBounds
                model: palette.rowCount
                // Row height read from the view itself: the delegate scope
                // does not resolve the root `palette` id reliably.
                readonly property int itemHeight: Theme.spaceLg * 2
                // The shell owns the selection; the view follows it.
                currentIndex: shell.paletteIndex
                onCurrentIndexChanged: positionViewAtIndex(currentIndex, ListView.Contain)

                delegate: Rectangle {
                    id: row
                    required property int index

                    width: list.width
                    height: list.itemHeight
                    radius: Theme.radiusSm
                    // Selected row is the raised tier; unselected blends
                    // into the panel (both via tokens, no literals).
                    color: row.index === shell.paletteIndex
                           ? Theme.colorSurfaceSelected : Theme.colorSurface

                    Text {
                        x: Theme.spaceSm
                        anchors.verticalCenter: parent.verticalCenter
                        width: parent.width - Theme.spaceLg * 3
                        text: shell.paletteLabels[row.index]
                        color: Theme.colorText
                        font.pixelSize: Theme.fontDefault
                        elide: Text.ElideRight
                    }
                    Text {
                        anchors {
                            right: parent.right
                            rightMargin: Theme.spaceSm
                        }
                        anchors.verticalCenter: parent.verticalCenter
                        text: shell.paletteSequences[row.index]
                        color: Theme.colorTextDim
                        font.pixelSize: Theme.fontSmall
                    }
                }
            }

            Text {
                visible: palette.rowCount === 0
                text: qsTr("No matching commands")
                color: Theme.colorTextDim
                font.pixelSize: Theme.fontSmall
            }
        }
    }
}