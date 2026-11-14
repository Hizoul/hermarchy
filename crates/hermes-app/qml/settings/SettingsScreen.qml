// Card E3.4 settings shell: ONE rail seat hosting every E3 section behind a
// two-pane list + page `Loader`. Section list + the active page's qrc URL
// both come from the Settings bridge (`settings_bridge.rs`) — this file
// hardcodes no per-section page name (locked architecture, the card's D3
// block point 2/3). ALL state lives in the bridge; this is dumb binding +
// forwarding, mirroring NavRail.qml's shape for the section list itself.
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

import click.mmb2.hermarchy 1.0

Item {
    id: root

    // The active section page (smoke drivers reach its controls through it).
    property alias sectionItem: sectionLoader.item

    RowLayout {
        anchors.fill: parent
        spacing: 0

        // ── left pane: the section list ──
        Rectangle {
            Layout.preferredWidth: 180
            Layout.fillHeight: true
            color: Theme.colorSurface

            Column {
                anchors.fill: parent
                topPadding: Theme.spaceMd
                leftPadding: Theme.spaceSm
                rightPadding: Theme.spaceSm
                spacing: Theme.spaceXs

                Repeater {
                    model: settings.sectionIds.length

                    delegate: HButton {
                        id: sectionButton
                        required property int index

                        width: parent.width - 2 * Theme.spaceSm
                        text: settings.sectionLabels[index]
                        highlighted: settings.activeSection === settings.sectionIds[index]
                        font.pixelSize: Theme.fontDefault
                        activeFocusOnTab: true

                        background: Rectangle {
                            radius: Theme.radiusSm
                            color: sectionButton.highlighted
                                   ? Theme.colorSurfaceSelected
                                   : (sectionButton.hovered ? Theme.colorSurfaceHover
                                                            : Theme.colorSurface)
                            border.width: sectionButton.activeFocus ? 1 : 0
                            border.color: Theme.colorAccent
                        }

                        contentItem: Text {
                            text: sectionButton.text
                            color: sectionButton.highlighted ? Theme.colorText
                                                             : Theme.colorTextDim
                            font.pixelSize: Theme.fontDefault
                            horizontalAlignment: Text.AlignHCenter
                            verticalAlignment: Text.AlignVCenter
                        }

                        onClicked: settings.setActiveSection(settings.sectionIds[index])
                    }
                }
            }
        }

        // ── right pane: the active section's page ──
        Loader {
            id: sectionLoader
            Layout.fillWidth: true
            Layout.fillHeight: true
            source: settings.sectionPage
        }
    }
}
