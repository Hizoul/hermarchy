// Card Q6 session switcher (Ctrl+K): a palette-style popup listing the chat
// sessions (title + relative time), type-to-filter, arrows + Enter open,
// Esc closes. Same look as Palette.qml. Every interaction routes through
// shell.handleKey via the main.qml key sink; this file renders the Rust-owned
// rows (shell.switcherLabels / switcherMeta, the filtered selection and the
// query buffer). No TextField: the query is a rendered buffer.
import QtQuick

import click.mmb2.hermarchy 1.0

Item {
    id: switcher
    anchors.fill: parent

    visible: shell.switcherOpen

    // Scrim: dims the chat and swallows clicks while the switcher is open.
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
        border.width: Theme.borderWidth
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
                    text: shell.switcherQuery
                    color: Theme.colorText
                    font.pixelSize: Theme.fontDefault
                    elide: Text.ElideRight
                }
                Text {
                    x: Theme.spaceSm
                    anchors.verticalCenter: parent.verticalCenter
                    width: parent.width - Theme.spaceMd
                    visible: shell.switcherQuery === ""
                    text: qsTr("Filter sessions — Enter opens, Esc closes")
                    color: Theme.colorTextDim
                    font.pixelSize: Theme.fontDefault
                    elide: Text.ElideRight
                }
            }

            Rectangle {
                width: parent.width
                height: Theme.borderWidth
                color: Theme.colorBorder
            }

            Repeater {
                model: shell.switcherLabels.length

                delegate: Rectangle {
                    id: row
                    required property int index

                    width: parent.width
                    height: Theme.spaceLg * 2
                    radius: Theme.radiusSm
                    // The selected row is the raised tier (tokens only).
                    color: row.index === shell.switcherIndex
                           ? Theme.colorSurfaceSelected : Theme.colorSurface

                    Text {
                        x: Theme.spaceSm
                        anchors.verticalCenter: parent.verticalCenter
                        width: parent.width - Theme.spaceLg * 6
                        text: shell.switcherLabels[row.index]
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
                        text: shell.switcherMeta[row.index]
                        color: Theme.colorTextDim
                        font.pixelSize: Theme.fontSmall
                    }
                }
            }

            Text {
                visible: shell.switcherLabels.length === 0
                text: qsTr("No matching sessions")
                color: Theme.colorTextDim
                font.pixelSize: Theme.fontSmall
            }
        }
    }
}
