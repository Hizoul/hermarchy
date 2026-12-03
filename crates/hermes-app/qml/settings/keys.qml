// Card E3.5 keys section: env/API-key variables over REST `api/env` — list
// grouped by category, masked-by-default values with an explicit reveal and
// copy, inline edit, confirm-gated delete, the add dialog and the
// gateway-restart prompt (confirm-gated). Port of mobile KeysScreen.kt's
// semantics (StateViews loading/error/empty, Theme tokens, Tab-navigable),
// not its Compose shapes. ALL state lives in the EnvKeys bridge
// (`keys_bridge.rs`); this file only binds properties and forwards commands
// (AGENTS.md: QML is dumb). The only local state is text the user is typing.
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

import click.mmb2.hermarchy 1.0

Item {
    id: root

    Component.onCompleted: {
        envKeys.activate("")
        envKeys.refresh()
    }

    // Qt 6 QML has no clipboard object: a hidden TextEdit carries the copy.
    TextEdit {
        id: clipboardCarrier
        visible: false
    }

    function copyValue(text) {
        clipboardCarrier.text = text
        clipboardCarrier.selectAll()
        clipboardCarrier.copy()
        envKeys.notifyCopied()
    }

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: Theme.spaceMd
        spacing: Theme.spaceSm

        // ── header: search + add + refresh ──
        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.spaceSm

            Label {
                text: qsTr("Keys")
                font.bold: true
                font.pixelSize: Theme.fontHeading
                color: Theme.colorText
            }

            Item { Layout.fillWidth: true }

            HTextField {
                id: searchField
                Layout.preferredWidth: 220
                placeholderText: qsTr("Search keys…")
                text: envKeys.searchQuery
                onTextEdited: envKeys.setSearchQuery(text)
            }

            HButton {
                text: qsTr("Add key")
                onClicked: envKeys.openAdd()
            }

            HButton {
                text: qsTr("Refresh")
                enabled: !envKeys.loading
                onClicked: envKeys.refresh()
            }
        }

        // ── restart prompt (pinned while a write is unapplied) ──
        Rectangle {
            visible: envKeys.keysChanged
            Layout.fillWidth: true
            implicitHeight: restartRow.implicitHeight + 2 * Theme.spaceMd
            radius: Theme.radiusSm
            color: Theme.colorWarningContainer
            border.width: 1
            border.color: Theme.colorWarning

            RowLayout {
                id: restartRow
                anchors.fill: parent
                anchors.margins: Theme.spaceMd
                spacing: Theme.spaceSm

                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 0

                    Label {
                        text: qsTr("Gateway restart required")
                        font.bold: true
                        color: Theme.colorWarning
                    }

                    Label {
                        Layout.fillWidth: true
                        text: qsTr("Environment changes take effect after a gateway restart.")
                        wrapMode: Text.Wrap
                        color: Theme.colorText
                        font.pixelSize: Theme.fontSmall
                    }
                }

                HButton {
                    text: envKeys.restarting ? qsTr("Restarting…") : qsTr("Restart gateway")
                    enabled: !envKeys.restarting
                    onClicked: envKeys.requestRestart()
                }
            }
        }

        // ── toast / error surface ──
        Label {
            Layout.fillWidth: true
            visible: envKeys.toast !== ""
            text: envKeys.toast
            color: Theme.colorAccent
            wrapMode: Text.Wrap
        }

        Label {
            Layout.fillWidth: true
            visible: envKeys.error !== "" && envKeys.totalCount > 0
            text: envKeys.error
            color: Theme.colorError
            wrapMode: Text.Wrap
        }

        // ── category chips (All = empty activeCategory) ──
        Flow {
            Layout.fillWidth: true
            spacing: Theme.spaceXs

            HButton {
                text: qsTr("All") + " (" + envKeys.totalCount + ")"
                highlighted: envKeys.activeCategory === ""
                font.pixelSize: Theme.fontSmall
                onClicked: envKeys.setActiveCategory("")
            }

            Repeater {
                model: envKeys.categories.length

                delegate: HButton {
                    id: chipButton
                    required property int index

                    text: envKeys.categories[index] + " (" + envKeys.categoryCounts[index] + ")"
                    highlighted: envKeys.activeCategory === envKeys.categories[index]
                    font.pixelSize: Theme.fontSmall
                    onClicked: envKeys.setActiveCategory(envKeys.categories[index])
                }
            }
        }

        // ── state views (loading / error / empty / no-match) ──
        Loader {
            Layout.fillWidth: true
            Layout.fillHeight: true
            active: envKeys.loading && envKeys.totalCount === 0
            sourceComponent: LoadingState { subtitle: qsTr("Loading keys…") }
        }

        Loader {
            Layout.fillWidth: true
            Layout.fillHeight: true
            active: !envKeys.loading && envKeys.error !== "" && envKeys.totalCount === 0
            sourceComponent: ErrorState {
                message: envKeys.error
                onRetry: envKeys.refresh()
            }
        }

        Loader {
            Layout.fillWidth: true
            Layout.fillHeight: true
            active: !envKeys.loading && envKeys.error === "" && envKeys.totalCount === 0
            sourceComponent: EmptyState {
                title: qsTr("No environment keys reported")
                subtitle: qsTr("Environment keys from Hermes will appear here.")
            }
        }

        Loader {
            Layout.fillWidth: true
            Layout.fillHeight: true
            active: envKeys.totalCount > 0 && envKeys.rowKeys.length === 0
            sourceComponent: EmptyState {
                title: qsTr("No matching keys")
                subtitle: qsTr("Try a different search term.")
                actionLabel: qsTr("Clear search")
                showAction: true
                onAction: {
                    searchField.text = ""
                    envKeys.setSearchQuery("")
                    envKeys.setActiveCategory("")
                }
            }
        }

        // ── the key list ──
        ListView {
            SmoothWheelHandler { flickable: keyList }
            id: keyList
            visible: envKeys.rowKeys.length > 0
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            spacing: Theme.spaceXs
            model: envKeys.rowKeys.length

            delegate: ColumnLayout {
                id: keyDelegate
                required property int index
                width: keyList.width
                spacing: Theme.spaceXs

                property string rowKey: envKeys.rowKeys[index]
                property bool rowIsSet: envKeys.rowIsSet[index] === "true"
                property bool rowRevealed: envKeys.rowRevealed[index] === "true"
                property bool rowDeleting: envKeys.rowDeleting[index] === "true"
                property bool editing: false
                property bool editShown: false

                // Group header (only under All with several categories).
                Label {
                    Layout.fillWidth: true
                    visible: envKeys.rowHeaders[index] !== ""
                    text: envKeys.rowHeaders[index]
                    font.bold: true
                    color: Theme.colorTextDim
                }

                Rectangle {
                    Layout.fillWidth: true
                    implicitHeight: cardColumn.implicitHeight + 2 * Theme.spaceMd
                    radius: Theme.radiusSm
                    color: Theme.colorSurface
                    border.width: 1
                    border.color: Theme.colorBorder

                    ColumnLayout {
                        id: cardColumn
                        anchors.fill: parent
                        anchors.margins: Theme.spaceMd
                        spacing: Theme.spaceXs

                        // header: name + status + delete
                        RowLayout {
                            Layout.fillWidth: true
                            spacing: Theme.spaceSm

                            ColumnLayout {
                                Layout.fillWidth: true
                                spacing: 0

                                Label {
                                    Layout.fillWidth: true
                                    text: keyDelegate.rowKey
                                    font.family: "monospace"
                                    font.bold: true
                                    color: Theme.colorText
                                    elide: Text.ElideRight
                                }

                                Label {
                                    text: envKeys.rowStatus[index]
                                    color: keyDelegate.rowIsSet ? Theme.colorSuccess : Theme.colorWarning
                                    font.pixelSize: Theme.fontSmall
                                }
                            }

                            HButton {
                                text: keyDelegate.rowDeleting ? qsTr("Deleting…") : qsTr("Delete")
                                enabled: !keyDelegate.rowDeleting
                                visible: !keyDelegate.editing
                                onClicked: envKeys.requestDelete(keyDelegate.rowKey)
                            }
                        }

                        Label {
                            Layout.fillWidth: true
                            visible: envKeys.rowDescriptions[index] !== ""
                            text: envKeys.rowDescriptions[index]
                            color: Theme.colorTextDim
                            font.pixelSize: Theme.fontSmall
                            wrapMode: Text.Wrap
                        }

                        Label {
                            visible: envKeys.rowUrls[index] !== ""
                            text: envKeys.rowUrls[index]
                            color: Theme.colorAccent
                            font.pixelSize: Theme.fontSmall
                            elide: Text.ElideRight
                            Layout.fillWidth: true

                            MouseArea {
                                anchors.fill: parent
                                cursorShape: Qt.PointingHandCursor
                                onClicked: Qt.openUrlExternally(envKeys.rowUrls[index])
                            }
                        }

                        // value row OR inline edit form
                        ColumnLayout {
                            visible: keyDelegate.editing
                            Layout.fillWidth: true
                            spacing: Theme.spaceXs

                            HTextField {
                                id: editField
                                Layout.fillWidth: true
                                placeholderText: qsTr("Key value")
                                echoMode: keyDelegate.editShown ? TextInput.Normal : TextInput.Password
                                onAccepted: saveEdit.clicked()
                            }

                            RowLayout {
                                Layout.fillWidth: true

                                Item { Layout.fillWidth: true }

                                HButton {
                                    text: keyDelegate.editShown ? qsTr("Hide") : qsTr("Show")
                                    onClicked: keyDelegate.editShown = !keyDelegate.editShown
                                }

                                HButton {
                                    text: qsTr("Cancel")
                                    onClicked: keyDelegate.editing = false
                                }

                                HButton {
                                    id: saveEdit
                                    text: qsTr("Save")
                                    onClicked: {
                                        envKeys.updateKey(keyDelegate.rowKey, editField.text)
                                        keyDelegate.editing = false
                                    }
                                }
                            }
                        }

                        RowLayout {
                            visible: !keyDelegate.editing
                            Layout.fillWidth: true
                            spacing: Theme.spaceXs

                            Label {
                                Layout.fillWidth: true
                                text: envKeys.rowValues[index]
                                font.family: "monospace"
                                elide: Text.ElideRight
                                color: keyDelegate.rowIsSet ? Theme.colorText : Theme.colorTextDim
                            }

                            HButton {
                                visible: keyDelegate.rowIsSet
                                text: keyDelegate.rowRevealed ? qsTr("Hide value") : qsTr("Reveal")
                                font.pixelSize: Theme.fontSmall
                                onClicked: keyDelegate.rowRevealed
                                           ? envKeys.hide(keyDelegate.rowKey)
                                           : envKeys.reveal(keyDelegate.rowKey)
                            }

                            HButton {
                                visible: keyDelegate.rowRevealed && envKeys.rowValues[index] !== ""
                                text: qsTr("Copy value")
                                font.pixelSize: Theme.fontSmall
                                onClicked: root.copyValue(envKeys.rowValues[index])
                            }

                            HButton {
                                text: qsTr("Edit")
                                font.pixelSize: Theme.fontSmall
                                onClicked: {
                                    editField.text = keyDelegate.rowRevealed ? envKeys.rowValues[index] : ""
                                    keyDelegate.editShown = false
                                    keyDelegate.editing = true
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // ── delete confirm (engine-owned gate) ──
    HPopup {
        id: deletePopup
        parent: Overlay.overlay
        anchors.centerIn: parent
        modal: true
        closePolicy: Popup.NoAutoClose
        // Shown by the engine's gate (Popup has no writable `open`); closed
        // only through its buttons, so the binding is never broken.
        visible: envKeys.deleteTarget !== ""

        contentItem: ColumnLayout {
            spacing: Theme.spaceSm

            Label {
                text: qsTr("Delete Key?")
                font.bold: true
                color: Theme.colorText
            }

            Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                text: qsTr("Are you sure you want to delete environment key \"%1\"? Changes take effect after restarting the gateway.").arg(envKeys.deleteTarget)
                color: Theme.colorText
            }

            RowLayout {
                Layout.fillWidth: true

                Item { Layout.fillWidth: true }

                HButton {
                    text: qsTr("Cancel")
                    onClicked: envKeys.dismissDelete()
                }

                HButton {
                    text: qsTr("Delete")
                    onClicked: envKeys.confirmDelete()
                }
            }
        }
    }

    // ── restart confirm (engine-owned gate) ──
    HPopup {
        id: restartPopup
        parent: Overlay.overlay
        anchors.centerIn: parent
        modal: true
        closePolicy: Popup.NoAutoClose
        visible: envKeys.restartConfirmOpen

        contentItem: ColumnLayout {
            spacing: Theme.spaceSm

            Label {
                text: qsTr("Restart gateway?")
                font.bold: true
                color: Theme.colorText
            }

            Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                text: qsTr("Environment changes take effect after a gateway restart.")
                color: Theme.colorText
            }

            RowLayout {
                Layout.fillWidth: true

                Item { Layout.fillWidth: true }

                HButton {
                    text: qsTr("Cancel")
                    onClicked: envKeys.dismissRestart()
                }

                HButton {
                    text: qsTr("Restart gateway")
                    onClicked: envKeys.confirmRestart()
                }
            }
        }
    }

    // ── add dialog (engine owns open/adding; the fields are typed text) ──
    HPopup {
        id: addPopup
        parent: Overlay.overlay
        anchors.centerIn: parent
        modal: true
        closePolicy: Popup.NoAutoClose
        visible: envKeys.addOpen

        onClosed: {
            nameField.text = ""
            valueField.text = ""
            valueShown = false
        }

        property bool valueShown: false

        contentItem: ColumnLayout {
            spacing: Theme.spaceSm

            Label {
                text: qsTr("Add Environment Key")
                font.bold: true
                color: Theme.colorText
            }

            HTextField {
                id: nameField
                Layout.fillWidth: true
                enabled: !envKeys.adding
                placeholderText: qsTr("Key name, e.g. OPENAI_API_KEY")
            }

            RowLayout {
                Layout.fillWidth: true

                HTextField {
                    id: valueField
                    Layout.fillWidth: true
                    enabled: !envKeys.adding
                    placeholderText: qsTr("Key value, e.g. sk-...")
                    echoMode: addPopup.valueShown ? TextInput.Normal : TextInput.Password
                }

                HButton {
                    text: addPopup.valueShown ? qsTr("Hide") : qsTr("Show")
                    onClicked: addPopup.valueShown = !addPopup.valueShown
                }
            }

            RowLayout {
                Layout.fillWidth: true

                Item { Layout.fillWidth: true }

                HButton {
                    text: qsTr("Cancel")
                    enabled: !envKeys.adding
                    onClicked: envKeys.dismissAdd()
                }

                HButton {
                    text: envKeys.adding ? qsTr("Adding…") : qsTr("Add key")
                    enabled: !envKeys.adding && nameField.text.trim() !== "" && valueField.text.trim() !== ""
                    onClicked: envKeys.addKey(nameField.text, valueField.text)
                }
            }
        }
    }
}
