// Card T6 nav rail: one button per registry screen (shell.screenLabels) —
// the rail, the palette and the stack all derive from the ONE screens
// table, so they cannot drift. Clicking (or activating a focused button)
// runs the SAME registry action the keyboard would: shell.navTo routes
// through the dispatcher. Tab traversal reaches the buttons (Qt native —
// the Tab-traversal boundary in docs/protocol-notes.md); focus is visible
// via the accent border.
import QtQuick
import QtQuick.Controls

import click.mmb2.hermarchy 1.0

Item {
    id: rail

    // ── inputs (the parent page binds these to the Shell / chat / app state) ──
    property var screenIds: []
    property var screenLabels: []
    property var screenHints: []
    property var screenShortLabels: []
    property string currentScreen: ""
    property bool collapsed: false
    // "connected" | "reconnecting" | "reauthenticating" | "offline" (Rust maps the gateway label).
    property string connectionState: "offline"
    property string profileName: ""

    // ── outputs ──
    signal navRequested(int index)
    signal toggleRequested()
    signal connectRequested()

    readonly property int expandedWidth: Math.round(Theme.fontDefault * 9)
    readonly property int collapsedWidth: Math.round(Theme.fontDefault * 3.5)

    width: collapsed ? collapsedWidth : expandedWidth

    // Flat hairline on the rail's right edge (no shadow, no chrome).
    Rectangle {
        anchors {
            top: parent.top
            bottom: parent.bottom
            right: parent.right
        }
        width: Theme.borderWidth
        color: Theme.colorBorder
    }

    // Collapse / expand. Same action as Ctrl+B (app.toggle_rail).
    HButton {
        id: toggle
        anchors {
            top: parent.top
            left: parent.left
            right: parent.right
            topMargin: Theme.spaceMd
            leftMargin: Theme.spaceSm
            rightMargin: Theme.spaceSm + Theme.borderWidth
        }
        flat: true
        text: rail.collapsed ? ">>" : "<<"
        leftPadding: 0
        rightPadding: 0
        font.pixelSize: Theme.fontSmall
        activeFocusOnTab: true
        ToolTip.visible: hovered
        ToolTip.delay: 400
        ToolTip.text: rail.collapsed ? qsTr("Expand rail (Ctrl+B)")
                                     : qsTr("Collapse rail (Ctrl+B)")
        onClicked: rail.toggleRequested()
    }

    Column {
        id: entries
        anchors {
            top: toggle.bottom
            left: parent.left
            topMargin: Theme.spaceMd
            leftMargin: Theme.spaceSm
        }
        width: rail.width - 2 * Theme.spaceSm - Theme.borderWidth
        spacing: Theme.spaceXs

        Repeater {
            model: rail.screenIds.length

            delegate: HButton {
                id: navButton
                required property int index

                readonly property string screenId: rail.screenIds[index]
                readonly property string hint: rail.screenHints[index] || ""
                // "^1" → "Ctrl+1" for the tooltip; the label keeps the registry name.
                readonly property string tooltipKeys: hint.replace("^", "Ctrl+")

                width: entries.width
                text: rail.screenLabels[index]
                highlighted: rail.currentScreen === screenId
                font.pixelSize: Theme.fontDefault
                activeFocusOnTab: true
                leftPadding: 0
                rightPadding: 0

                ToolTip.visible: hovered
                ToolTip.delay: 400
                ToolTip.text: tooltipKeys !== ""
                              ? qsTr("%1 (%2)").arg(text).arg(tooltipKeys)
                              : text

                background: Rectangle {
                    radius: Theme.radiusSm
                    color: navButton.highlighted
                           ? Theme.colorSurfaceSelected
                           : (navButton.hovered ? Theme.colorSurfaceHover
                                                : Theme.colorSurface)
                    border.width: navButton.activeFocus ? Theme.borderWidth : 0
                    border.color: Theme.colorAccent
                }

                contentItem: Item {
                    implicitHeight: Math.max(expandedLabel.implicitHeight,
                                             hintLabel.implicitHeight)

                    // Expanded: label left, shortcut hint right (dim, small).
                    Text {
                        id: expandedLabel
                        visible: !rail.collapsed
                        anchors {
                            left: parent.left
                            leftMargin: Theme.spaceSm
                            verticalCenter: parent.verticalCenter
                        }
                        text: navButton.text
                        color: navButton.highlighted ? Theme.colorText
                                                     : Theme.colorTextDim
                        font.family: Theme.fontFamily
                        font.pixelSize: Theme.fontDefault
                    }
                    Text {
                        id: hintLabel
                        visible: !rail.collapsed && navButton.hint !== ""
                        anchors {
                            right: parent.right
                            rightMargin: Theme.spaceSm
                            verticalCenter: parent.verticalCenter
                        }
                        text: navButton.hint
                        color: Theme.colorTextDim
                        font.family: Theme.fontFamily
                        font.pixelSize: Theme.fontSmall
                    }

                    // Collapsed: the initials strip.
                    Text {
                        visible: rail.collapsed
                        anchors.centerIn: parent
                        text: rail.screenShortLabels[navButton.index] || ""
                        color: navButton.highlighted ? Theme.colorText
                                                     : Theme.colorTextDim
                        font.family: Theme.fontFamily
                        font.pixelSize: Theme.fontDefault
                    }
                }

                onClicked: rail.navRequested(navButton.index)
            }
        }
    }

    // Connection indicator, pinned to the bottom. Click = go to Connect.
    Item {
        id: status
        anchors {
            left: parent.left
            right: parent.right
            bottom: parent.bottom
            leftMargin: Theme.spaceSm
            rightMargin: Theme.spaceSm + Theme.borderWidth
            bottomMargin: Theme.spaceSm
        }
        height: Math.max(dot.height, statusText.implicitHeight)

        readonly property color dotColor: rail.connectionState === "connected"
                                          ? Theme.colorSuccess
                                          : (rail.connectionState === "reconnecting"
                                             || rail.connectionState === "reauthenticating"
                                             ? Theme.colorWarning : Theme.colorTextDim)
        readonly property string stateWord: rail.connectionState === "connected"
                                            ? qsTr("connected")
                                            : (rail.connectionState === "reconnecting"
                                               ? qsTr("reconnecting")
                                               : (rail.connectionState === "reauthenticating"
                                                  ? qsTr("re-authenticating") : qsTr("offline")))
        readonly property string profileWord: rail.profileName !== ""
                                              ? rail.profileName : qsTr("no profile")

        Rectangle {
            id: dot
            anchors {
                left: parent.left
                verticalCenter: parent.verticalCenter
            }
            width: Theme.spaceMd
            height: width
            radius: width / 2
            color: status.dotColor
        }

        Column {
            id: statusText
            visible: !rail.collapsed
            anchors {
                left: dot.right
                leftMargin: Theme.spaceSm
                right: parent.right
                verticalCenter: parent.verticalCenter
            }
            // Profile on the first line (elided), state word under it so a
            // long profile name never hides the connection state.
            Text {
                width: parent.width
                elide: Text.ElideRight
                text: status.profileWord
                color: Theme.colorText
                font.family: Theme.fontFamily
                font.pixelSize: Theme.fontSmall
            }
            Text {
                width: parent.width
                elide: Text.ElideRight
                text: status.stateWord
                color: status.dotColor
                font.family: Theme.fontFamily
                font.pixelSize: Theme.fontSmall
            }
        }

        MouseArea {
            id: statusArea
            anchors.fill: parent
            hoverEnabled: true
            cursorShape: Qt.PointingHandCursor
            onClicked: rail.connectRequested()
            ToolTip.visible: containsMouse
            ToolTip.delay: 400
            ToolTip.text: status.profileWord + " · " + status.stateWord
        }
    }
}