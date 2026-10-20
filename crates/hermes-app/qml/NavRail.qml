// Card T6 nav rail: one button per registry screen (shell.screenLabels) —
// the rail, the palette and the stack all derive from the ONE screens
// table, so they cannot drift. Clicking (or activating a focused button)
// runs the SAME registry action the keyboard would: shell.navTo routes
// through the dispatcher. Tab traversal reaches the buttons (Qt native —
// the Tab-traversal boundary in docs/protocol-notes.md); focus is visible
// via the accent border.
import QtQuick
import QtQuick.Controls

import com.m57.rustyhermes 1.0

Item {
    id: rail
    width: 108

    Column {
        anchors.fill: parent
        topPadding: Theme.spaceMd
        leftPadding: Theme.spaceSm
        spacing: Theme.spaceXs

        Repeater {
            model: shell.screenLabels.length

            delegate: HButton {
                id: navButton
                required property int index

                width: rail.width - 2 * Theme.spaceSm
                text: shell.screenLabels[index]
                highlighted: shell.currentScreen === shell.screenIds[index]
                font.pixelSize: Theme.fontDefault
                activeFocusOnTab: true

                background: Rectangle {
                    radius: Theme.radiusSm
                    color: navButton.highlighted
                           ? Theme.colorSurfaceSelected
                           : (navButton.hovered ? Theme.colorSurfaceHover
                                                : Theme.colorSurface)
                    border.width: navButton.activeFocus ? 1 : 0
                    border.color: Theme.colorAccent
                }

                contentItem: Text {
                    text: navButton.text
                    color: navButton.highlighted ? Theme.colorText
                                                 : Theme.colorTextDim
                    font.pixelSize: Theme.fontDefault
                    horizontalAlignment: Text.AlignHCenter
                    verticalAlignment: Text.AlignVCenter
                }

                onClicked: shell.navTo(navButton.index)
            }
        }
    }
}