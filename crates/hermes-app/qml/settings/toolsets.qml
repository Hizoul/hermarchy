// Card E3.7 toolsets section — the list page: toolset rows with an
// enable/disable switch, search + the status filter, and a drill-in into
// the detail page (toolsets_detail.qml, loaded below by the same bridge).
// Port of mobile ToolsetsScreen (SEMANTICS, not Compose shapes — card rule
// 7). ALL state lives in the Toolsets bridge (`toolsets_bridge.rs`); this
// file binds properties and forwards commands (AGENTS.md: QML is dumb).
// Rows are JSON strings from the engine — parsed here, nothing computed.
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

import click.mmb2.hermarchy 1.0

Item {
    id: root

    Component.onCompleted: {
        toolsets.activate("")
        toolsets.refresh()
    }

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: Theme.spaceMd
        spacing: Theme.spaceSm
        visible: toolsets.detailName === ""

        // ── header: title + search + status filter ──
        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.spaceSm

            Label {
                text: qsTr("Toolsets")
                font.bold: true
                font.pixelSize: Theme.fontHeading
                color: Theme.colorText
            }

            Item { Layout.fillWidth: true }

            HTextField {
                Layout.preferredWidth: 220
                placeholderText: qsTr("Search toolsets")
                text: toolsets.searchQuery
                onTextEdited: toolsets.setSearchQuery(text)
            }

            Repeater {
                model: [
                    { key: "all", label: qsTr("All") },
                    { key: "enabled", label: qsTr("Enabled") },
                    { key: "disabled", label: qsTr("Disabled") }
                ]

                delegate: HButton {
                    required property var modelData
                    text: modelData.label
                    highlighted: toolsets.statusFilter === modelData.key
                    font.pixelSize: Theme.fontSmall
                    activeFocusOnTab: true
                    onClicked: toolsets.setStatusFilter(modelData.key)
                }
            }

            HButton {
                text: qsTr("Refresh")
                enabled: !toolsets.listLoading
                onClicked: toolsets.refresh()
            }
        }

        // ── toast / error surface ──
        Label {
            Layout.fillWidth: true
            visible: toolsets.toast !== ""
            text: toolsets.toast
            color: Theme.colorAccent
            wrapMode: Text.Wrap
        }

        Label {
            Layout.fillWidth: true
            visible: toolsets.listError !== ""
            text: toolsets.listError
            color: Theme.colorError
            wrapMode: Text.Wrap
        }

        // ── states (StateViews port: loading / error / empty) ──
        Loader {
            Layout.fillWidth: true
            Layout.fillHeight: true
            active: toolsets.listLoading && toolsets.listRows.length === 0
            sourceComponent: LoadingState { subtitle: qsTr("Loading toolsets…") }
        }

        Loader {
            Layout.fillWidth: true
            Layout.fillHeight: true
            active: !toolsets.listLoading && toolsets.listError !== "" && toolsets.listRows.length === 0
            sourceComponent: ErrorState {
                message: toolsets.listError
                onRetry: toolsets.refresh()
            }
        }

        Loader {
            Layout.fillWidth: true
            Layout.fillHeight: true
            active: !toolsets.listLoading && toolsets.listError === "" && toolsets.listRows.length === 0
            sourceComponent: EmptyState {
                title: qsTr("No toolsets reported")
                subtitle: qsTr("Verify configuration or retry")
            }
        }

        // ── the rows ──
        ListView {
            SmoothWheelHandler { flickable: rowList }
            id: rowList
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: toolsets.listRows.length > 0
            clip: true
            spacing: Theme.spaceXs
            model: toolsets.listRows

            delegate: Rectangle {
                id: rowCard
                required property string modelData
                readonly property var row: JSON.parse(modelData)

                width: rowList.width
                height: rowLayout.implicitHeight + 2 * Theme.spaceSm
                radius: Theme.radiusSm
                color: rowHover.hovered ? Theme.colorSurfaceHover : Theme.colorSurface
                border.width: rowOpen.activeFocus ? 1 : 0
                border.color: Theme.colorAccent

                HoverHandler { id: rowHover }

                RowLayout {
                    id: rowLayout
                    anchors.fill: parent
                    anchors.margins: Theme.spaceSm
                    spacing: Theme.spaceSm

                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 2

                        Label {
                            text: rowCard.row.title
                            font.bold: true
                            color: Theme.colorText
                        }

                        Label {
                            visible: !!rowCard.row.description
                            text: rowCard.row.description || ""
                            color: Theme.colorTextDim
                            font.pixelSize: Theme.fontSmall
                            wrapMode: Text.Wrap
                            Layout.fillWidth: true
                        }

                        // readiness cues: availability + configuration
                        RowLayout {
                            spacing: Theme.spaceSm

                            Label {
                                visible: rowCard.row.available !== null
                                text: rowCard.row.available ? qsTr("Available") : qsTr("Unavailable")
                                color: rowCard.row.available ? Theme.colorSuccess : Theme.colorWarning
                                font.pixelSize: Theme.fontSmall
                            }

                            Label {
                                visible: rowCard.row.configured !== null
                                text: rowCard.row.configured ? qsTr("Configured") : qsTr("Not configured")
                                color: rowCard.row.configured ? Theme.colorSuccess : Theme.colorWarning
                                font.pixelSize: Theme.fontSmall
                            }
                        }

                        // tool chips — one scrolling strip, never a stack
                        Flickable {
                            Layout.fillWidth: true
                            visible: rowCard.row.tools.length > 0
                            height: chipRow.implicitHeight
                            contentWidth: chipRow.implicitWidth
                            flickableDirection: Flickable.HorizontalFlick
                            clip: true

                            Row {
                                id: chipRow
                                spacing: Theme.spaceXs

                                Repeater {
                                    model: rowCard.row.tools
                                    delegate: Label {
                                        required property string modelData
                                        text: modelData
                                        font.pixelSize: Theme.fontSmall
                                        font.family: Theme.fontMonoFamily
                                        color: Theme.colorTextDim
                                    }
                                }
                            }
                        }
                    }

                    HSwitch {
                        checked: rowCard.row.enabled
                        activeFocusOnTab: true
                        onClicked: toolsets.toggle(rowCard.row.name)
                    }

                    HButton {
                        id: rowOpen
                        text: qsTr("Open")
                        activeFocusOnTab: true
                        onClicked: toolsets.openDetail(rowCard.row.name)
                    }
                }
            }
        }
    }

    // Drill-in: the detail page replaces the list while a toolset is open.
    Loader {
        anchors.fill: parent
        active: toolsets.detailName !== ""
        source: active ? Qt.resolvedUrl("toolsets_detail.qml") : ""
    }
}
