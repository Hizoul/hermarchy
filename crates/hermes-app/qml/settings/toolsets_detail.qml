// Card E3.7 toolsets section — the detail page (loaded by toolsets.qml when a
// toolset is open): the active search/extract backend cues, the provider
// cards (use-this-backend, Nous sign-in cue, readiness badge), the env-key
// editor (save / reveal / clear with a confirm), and the post-setup runner
// with its live status tail. Port of mobile ToolsetDetailScreen
// (SEMANTICS, card rule 7). ALL state lives in the Toolsets bridge; this file
// binds properties and forwards commands. Provider rows are JSON strings
// from the engine (env rows nested) — parsed here, nothing computed.
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

import click.mmb2.hermarchy 1.0

Item {
    id: root

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: Theme.spaceMd
        spacing: Theme.spaceSm

        // ── header: back + title + refresh ──
        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.spaceSm

            HButton {
                text: qsTr("Back")
                activeFocusOnTab: true
                onClicked: toolsets.closeDetail()
            }

            Label {
                text: toolsets.detailTitle
                font.bold: true
                font.pixelSize: Theme.fontHeading
                color: Theme.colorText
            }

            Item { Layout.fillWidth: true }

            HButton {
                text: qsTr("Refresh")
                enabled: !toolsets.detailLoading
                activeFocusOnTab: true
                onClicked: toolsets.refreshDetail()
            }
        }

        Label {
            Layout.fillWidth: true
            visible: toolsets.toast !== ""
            text: toolsets.toast
            color: Theme.colorAccent
            wrapMode: Text.Wrap
        }

        Label {
            Layout.fillWidth: true
            visible: toolsets.detailError !== ""
            text: toolsets.detailError
            color: Theme.colorError
            wrapMode: Text.Wrap
        }

        // active backend cues (web toolset only; empty for the rest)
        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.spaceSm
            visible: toolsets.activeSearchBackend !== "" || toolsets.activeExtractBackend !== ""

            Label {
                visible: toolsets.activeSearchBackend !== ""
                text: qsTr("Search: %1").arg(toolsets.activeSearchBackend)
                color: Theme.colorTextDim
                font.pixelSize: Theme.fontSmall
            }

            Label {
                visible: toolsets.activeExtractBackend !== ""
                text: qsTr("Extract: %1").arg(toolsets.activeExtractBackend)
                color: Theme.colorTextDim
                font.pixelSize: Theme.fontSmall
            }
        }

        // ── states ──
        Loader {
            Layout.fillWidth: true
            Layout.fillHeight: true
            active: toolsets.detailLoading && toolsets.providerRows.length === 0
            sourceComponent: LoadingState { subtitle: qsTr("Loading toolset…") }
        }

        Loader {
            Layout.fillWidth: true
            Layout.fillHeight: true
            active: !toolsets.detailLoading && toolsets.detailError !== "" && toolsets.providerRows.length === 0
            sourceComponent: ErrorState {
                message: toolsets.detailError
                onRetry: toolsets.refreshDetail()
            }
        }

        Loader {
            Layout.fillWidth: true
            Layout.fillHeight: true
            active: !toolsets.detailLoading && toolsets.detailError === "" && toolsets.providerRows.length === 0
            sourceComponent: EmptyState {
                title: qsTr("No configurable backends for this toolset")
            }
        }

        // ── provider cards ──
        HScrollView {
            id: smoothScroll1
            SmoothWheelHandler { flickable: smoothScroll1.contentItem }
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: toolsets.providerRows.length > 0
            clip: true

            ColumnLayout {
                width: parent.width
                spacing: Theme.spaceSm

                Repeater {
                    model: toolsets.providerRows

                    delegate: Rectangle {
                        id: card
                        required property string modelData
                        readonly property var provider: JSON.parse(modelData)

                        Layout.fillWidth: true
                        implicitHeight: cardColumn.implicitHeight + 2 * Theme.spaceSm
                        radius: Theme.radiusSm
                        color: Theme.colorSurface
                        border.width: 1
                        border.color: Theme.colorBorder

                        ColumnLayout {
                            id: cardColumn
                            anchors.fill: parent
                            anchors.margins: Theme.spaceSm
                            spacing: Theme.spaceXs

                            // header line: name, tag, badges, expand toggle
                            RowLayout {
                                Layout.fillWidth: true
                                spacing: Theme.spaceSm

                                Label {
                                    text: card.provider.name
                                    font.bold: true
                                    color: Theme.colorText
                                }

                                Label {
                                    visible: !!card.provider.tag
                                    text: card.provider.tag || ""
                                    color: Theme.colorTextDim
                                    font.pixelSize: Theme.fontSmall
                                }

                                Label {
                                    visible: !!card.provider.badge
                                    text: card.provider.badge || ""
                                    color: Theme.colorTextDim
                                    font.pixelSize: Theme.fontSmall
                                }

                                Label {
                                    visible: card.provider.is_active
                                    text: qsTr("Active")
                                    color: Theme.colorSuccess
                                    font.pixelSize: Theme.fontSmall
                                    font.bold: true
                                }

                                Label {
                                    text: card.provider.status_text
                                    color: card.provider.status_kind === "success"
                                           ? Theme.colorSuccess : Theme.colorWarning
                                    font.pixelSize: Theme.fontSmall
                                }

                                Item { Layout.fillWidth: true }

                                HButton {
                                    text: card.provider.expanded ? qsTr("Hide") : qsTr("Show")
                                    activeFocusOnTab: true
                                    onClicked: toolsets.toggleProviderExpanded(card.provider.name)
                                }
                            }

                            // expanded body
                            ColumnLayout {
                                Layout.fillWidth: true
                                visible: card.provider.expanded
                                spacing: Theme.spaceXs

                                HButton {
                                    visible: !card.provider.is_active
                                    text: qsTr("Use this backend")
                                    enabled: toolsets.selectingProvider === ""
                                    activeFocusOnTab: true
                                    onClicked: toolsets.selectProvider(card.provider.name)
                                }

                                Label {
                                    visible: card.provider.requires_nous_auth
                                    Layout.fillWidth: true
                                    text: qsTr("Requires Nous Portal sign-in to activate")
                                    color: Theme.colorTextDim
                                    font.pixelSize: Theme.fontSmall
                                    wrapMode: Text.Wrap
                                }

                                Label {
                                    visible: card.provider.env_vars.length === 0
                                    text: qsTr("No API key required")
                                    color: Theme.colorTextDim
                                    font.pixelSize: Theme.fontSmall
                                }

                                // env-var rows
                                Repeater {
                                    model: card.provider.env_vars

                                    delegate: ColumnLayout {
                                        id: envRow
                                        required property var modelData
                                        Layout.fillWidth: true
                                        spacing: 2

                                        RowLayout {
                                            Layout.fillWidth: true
                                            spacing: Theme.spaceSm

                                            Label {
                                                text: envRow.modelData.key
                                                font.family: Theme.fontMonoFamily
                                                color: Theme.colorText
                                            }

                                            Label {
                                                text: envRow.modelData.is_set ? qsTr("Set") : qsTr("Not set")
                                                color: envRow.modelData.is_set ? Theme.colorSuccess : Theme.colorWarning
                                                font.pixelSize: Theme.fontSmall
                                            }

                                            Item { Layout.fillWidth: true }

                                            HButton {
                                                visible: envRow.modelData.revealed === null
                                                text: qsTr("Reveal")
                                                enabled: envRow.modelData.is_set && !envRow.modelData.saving && !envRow.modelData.deleting
                                                activeFocusOnTab: true
                                                onClicked: toolsets.revealEnv(envRow.modelData.key)
                                            }

                                            HButton {
                                                visible: envRow.modelData.revealed !== null
                                                text: qsTr("Hide")
                                                activeFocusOnTab: true
                                                onClicked: toolsets.hideEnv(envRow.modelData.key)
                                            }

                                            HButton {
                                                text: qsTr("Clear")
                                                visible: envRow.modelData.is_set
                                                enabled: !envRow.modelData.saving && !envRow.modelData.deleting
                                                activeFocusOnTab: true
                                                onClicked: toolsets.requestDeleteEnv(envRow.modelData.key)
                                            }
                                        }

                                        Label {
                                            visible: envRow.modelData.revealed !== null
                                            Layout.fillWidth: true
                                            text: envRow.modelData.revealed || ""
                                            font.family: Theme.fontMonoFamily
                                            color: Theme.colorTextDim
                                            wrapMode: Text.WrapAnywhere
                                        }

                                        // value entry: a blank save is never sent (engine guard)
                                        RowLayout {
                                            Layout.fillWidth: true
                                            spacing: Theme.spaceSm

                                            HTextField {
                                                id: valueField
                                                Layout.fillWidth: true
                                                placeholderText: envRow.modelData.prompt
                                                                 || envRow.modelData.key
                                                echoMode: TextInput.Password
                                                activeFocusOnTab: true
                                            }

                                            HButton {
                                                text: qsTr("Save")
                                                enabled: valueField.text.trim() !== ""
                                                         && !envRow.modelData.saving
                                                activeFocusOnTab: true
                                                onClicked: {
                                                    toolsets.saveEnv(envRow.modelData.key, valueField.text)
                                                    valueField.text = ""
                                                }
                                            }
                                        }

                                        Label {
                                            visible: !!envRow.modelData.url
                                            text: envRow.modelData.url || ""
                                            color: Theme.colorTextDim
                                            font.pixelSize: Theme.fontSmall
                                        }
                                    }
                                }

                                // post-setup runner (live status tail)
                                Rectangle {
                                    visible: !!card.provider.post_setup
                                    Layout.fillWidth: true
                                    implicitHeight: runnerColumn.implicitHeight + 2 * Theme.spaceSm
                                    radius: Theme.radiusSm
                                    color: Theme.colorSurfaceHover

                                    ColumnLayout {
                                        id: runnerColumn
                                        anchors.fill: parent
                                        anchors.margins: Theme.spaceSm
                                        spacing: Theme.spaceXs

                                        RowLayout {
                                            Layout.fillWidth: true
                                            spacing: Theme.spaceSm

                                            Label {
                                                Layout.fillWidth: true
                                                text: card.provider.installed
                                                      ? qsTr("Dependencies are installed")
                                                      : qsTr("Installs missing dependencies for this backend")
                                                color: Theme.colorTextDim
                                                font.pixelSize: Theme.fontSmall
                                                wrapMode: Text.Wrap
                                            }

                                            Label {
                                                visible: card.provider.runner_done_text !== ""
                                                text: card.provider.runner_done_text
                                                font.pixelSize: Theme.fontSmall
                                                font.bold: true
                                                color: card.provider.runner_done_text.indexOf("finished") !== -1
                                                       ? Theme.colorSuccess : Theme.colorError
                                            }

                                            HButton {
                                                text: card.provider.runner_running
                                                      ? qsTr("Running…")
                                                      : (card.provider.installed ? qsTr("Re-run setup") : qsTr("Run setup"))
                                                enabled: !card.provider.runner_running
                                                activeFocusOnTab: true
                                                onClicked: toolsets.runPostSetup(card.provider.post_setup)
                                            }
                                        }

                                        HTextArea {
                                            visible: card.provider.runner_running || card.provider.runner_lines.length > 0
                                            Layout.fillWidth: true
                                            readOnly: true
                                            text: card.provider.runner_lines.length > 0
                                                  ? card.provider.runner_lines.join("\n")
                                                  : qsTr("Running…")
                                            font.family: Theme.fontMonoFamily
                                            font.pixelSize: Theme.fontSmall
                                            wrapMode: TextArea.NoWrap
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Destructive gate (mobile AlertDialog "Remove key?"): the engine only
    // sends the DELETE after Confirm; Cancel/Escape clears the pending key.
    HDialog {
        id: deleteDialog
        title: qsTr("Remove key?")
        modal: true
        standardButtons: Dialog.Ok | Dialog.Cancel

        Label {
            text: qsTr("This clears %1 from the environment.").arg(toolsets.pendingDeleteKey)
            wrapMode: Text.Wrap
        }

        onAccepted: toolsets.confirmDeleteEnv()
        onRejected: toolsets.cancelDeleteEnv()
    }

    Connections {
        target: toolsets
        function onToolsetsChanged() {
            if (toolsets.pendingDeleteKey !== "" && !deleteDialog.visible)
                deleteDialog.open()
            else if (toolsets.pendingDeleteKey === "" && deleteDialog.visible)
                deleteDialog.close()
        }
    }
}
