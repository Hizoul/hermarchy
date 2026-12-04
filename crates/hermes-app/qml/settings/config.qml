// Card E3.4 config section: schema browse (category tabs), the saved-config
// form editor (changed-keys-only Save) and the raw YAML editor — port of
// mobile ConfigScreen.kt's tab split SEMANTICS (StateViews loading/error/
// empty, Theme tokens, Tab-navigable), not its Compose shapes (card rule 7).
// ALL state lives in the Config bridge (`config_bridge.rs`); this file only
// binds properties and forwards commands (AGENTS.md: QML is dumb).
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

import click.mmb2.hermarchy 1.0

Item {
    id: root

    Component.onCompleted: {
        config.activate("")
        config.refresh()
    }

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: Theme.spaceMd
        spacing: Theme.spaceSm

        // ── header: raw/form toggle + search + save ──
        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.spaceSm

            Label {
                text: qsTr("Config")
                font.bold: true
                font.pixelSize: Theme.fontHeading
                color: Theme.colorText
            }

            Item { Layout.fillWidth: true }

            HTextField {
                id: searchField
                visible: !config.yamlMode
                Layout.preferredWidth: 220
                placeholderText: qsTr("Search")
                text: config.searchQuery
                onTextEdited: config.setSearchQuery(text)
            }

            HButton {
                text: config.yamlMode ? qsTr("Form view") : qsTr("Raw YAML")
                onClicked: config.toggleYamlMode()
            }

            HButton {
                visible: !config.yamlMode
                text: config.saving ? qsTr("Saving…") : qsTr("Save")
                enabled: config.hasPendingChanges && !config.saving
                onClicked: config.saveConfig()
            }

            HButton {
                visible: config.yamlMode
                text: config.yamlSaving ? qsTr("Saving…") : qsTr("Save YAML")
                enabled: !config.yamlSaving && !config.yamlLoading
                onClicked: config.saveYamlConfig()
            }
        }

        // ── toast / error surface ──
        Label {
            Layout.fillWidth: true
            visible: config.toast !== ""
            text: config.toast
            color: Theme.colorAccent
            wrapMode: Text.Wrap
        }

        Label {
            Layout.fillWidth: true
            visible: config.error !== "" && !config.yamlMode
            text: config.error
            color: Theme.colorError
            wrapMode: Text.Wrap
        }

        // ── raw YAML editor ──
        ColumnLayout {
            visible: config.yamlMode
            Layout.fillWidth: true
            Layout.fillHeight: true
            spacing: Theme.spaceXs

            Label {
                visible: config.yamlPath !== ""
                text: config.yamlPath
                color: Theme.colorTextDim
                font.pixelSize: Theme.fontSmall
            }

            Loader {
                Layout.fillWidth: true
                Layout.fillHeight: active
                visible: active
                active: config.yamlLoading
                sourceComponent: LoadingState { subtitle: qsTr("Loading raw config…") }
            }

            HScrollView {
                id: smoothScroll1
                SmoothWheelHandler { flickable: smoothScroll1.contentItem }
                visible: !config.yamlLoading
                Layout.fillWidth: true
                Layout.fillHeight: true

                HTextArea {
                    id: yamlArea
                    text: config.yamlText
                    wrapMode: TextArea.NoWrap
                    selectByMouse: true
                    onTextChanged: if (text !== config.yamlText) config.setYamlText(text)
                }
            }
        }

        // ── form editor: category tabs + rows ──
        ColumnLayout {
            visible: !config.yamlMode
            Layout.fillWidth: true
            Layout.fillHeight: true
            spacing: Theme.spaceXs

            Flow {
                Layout.fillWidth: true
                spacing: Theme.spaceXs

                Repeater {
                    model: config.categories.length

                    delegate: HButton {
                        id: tabButton
                        required property int index

                        text: config.categories[index]
                        highlighted: config.activeCategory === config.categories[index]
                        font.pixelSize: Theme.fontSmall
                        activeFocusOnTab: true

                        background: Rectangle {
                            radius: Theme.radiusSm
                            color: tabButton.highlighted
                                   ? Theme.colorSurfaceSelected
                                   : (tabButton.hovered ? Theme.colorSurfaceHover
                                                        : Theme.colorSurface)
                            border.width: tabButton.activeFocus ? 1 : 0
                            border.color: Theme.colorAccent
                        }

                        contentItem: Text {
                            text: tabButton.text
                            color: tabButton.highlighted ? Theme.colorText : Theme.colorTextDim
                            font.pixelSize: Theme.fontSmall
                        }

                        onClicked: config.setActiveCategory(config.categories[index])
                    }
                }
            }

            Loader {
                Layout.fillWidth: true
                Layout.fillHeight: active
                visible: active
                active: config.loading
                sourceComponent: LoadingState { subtitle: qsTr("Loading config…") }
            }

            Loader {
                Layout.fillWidth: true
                Layout.fillHeight: active
                visible: active
                active: !config.loading && config.error !== "" && config.rowKeys.length === 0
                sourceComponent: ErrorState {
                    message: config.error
                    onRetry: config.refresh()
                }
            }

            Loader {
                Layout.fillWidth: true
                Layout.fillHeight: active
                visible: active
                active: !config.loading && config.error === "" && config.rowKeys.length === 0
                sourceComponent: EmptyState {
                    title: qsTr("No fields in this category")
                    subtitle: qsTr("Try another category or clear the search filter.")
                }
            }

            // A bare ListView (a Flickable) instead of ScrollView: the
            // ScrollView wrapper left a large empty band above the rows.
            Item {
                Layout.fillWidth: true
                Layout.fillHeight: true
                visible: !config.loading && config.rowKeys.length > 0

                ListView {
                    SmoothWheelHandler { flickable: rowList }
                    id: rowList
                    anchors.fill: parent
                    clip: true
                    model: config.rowKeys.length
                    spacing: Theme.spaceXs
                    ScrollBar.vertical: HScrollBar { policy: ScrollBar.AsNeeded }

                    delegate: RowLayout {
                        id: rowDelegate
                        required property int index
                        width: rowList.width
                        spacing: Theme.spaceSm

                        property string rowKey: config.rowKeys[index]
                        property bool rowModified: config.rowModified[index] === "true"
                        property bool rowClearable: config.rowClearable[index] === "true"

                        ColumnLayout {
                            Layout.preferredWidth: 220
                            spacing: 0

                            Label {
                                text: config.rowLabels[index] + (rowDelegate.rowModified ? " *" : "")
                                color: Theme.colorText
                            }

                            Label {
                                text: rowDelegate.rowKey
                                color: Theme.colorTextDim
                                font.pixelSize: Theme.fontSmall
                            }
                        }

                        HTextField {
                            id: valueField
                            Layout.fillWidth: true
                            text: config.rowValues[index]
                            onEditingFinished: config.setField(rowDelegate.rowKey, text)
                        }

                        HButton {
                            text: qsTr("Default")
                            onClicked: config.resetField(rowDelegate.rowKey)
                        }

                        HButton {
                            visible: rowDelegate.rowClearable
                            text: qsTr("Clear")
                            onClicked: config.clearField(rowDelegate.rowKey)
                        }
                    }
                }
            }
        }
    }
}
