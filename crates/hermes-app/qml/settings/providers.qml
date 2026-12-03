// Card E3.8 providers + credentials section: OAuth provider rows (connect /
// disconnect), the re-auth flow panel (open-URL + manual code, device-code
// poll state, or the external CLI hint) and the credentials pool (browse /
// add / remove). Port of mobile ProvidersScreen + the SystemViewModel
// credential slice — SEMANTICS, not Compose shapes (card rule 7). ALL state
// lives in the Providers bridge (`providers_bridge.rs`); this file only binds
// properties and forwards commands (AGENTS.md: QML is dumb).
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

import click.mmb2.hermarchy 1.0

Item {
    id: root

    // Pending destructive actions (confirmed before the engine sees them).
    property string pendingDisconnectId: ""
    property string pendingDisconnectName: ""
    property string pendingRemoveProvider: ""
    property int pendingRemoveIndex: -1
    property string pendingRemoveLabel: ""

    // The add form clears its key field once the engine accepts a credential
    // (pool_added_seq bumps on accept; the shared notify is the only signal).
    property int lastAddSeq: 0

    readonly property var flowPhases: ["starting", "waiting_code", "polling", "done", "error", "show_cli"]
    readonly property bool flowVisible: flowPhases.indexOf(providers.flowPhase) !== -1

    Component.onCompleted: {
        providers.activate("")
        providers.refresh()
    }

    Connections {
        target: providers
        function onProvidersChanged() {
            if (providers.poolAddedSeq !== root.lastAddSeq) {
                root.lastAddSeq = providers.poolAddedSeq
                keyField.text = ""
            }
        }
    }

    function actionLabel(action) {
        switch (action) {
        case "connect": return qsTr("Connect")
        case "how_to_connect": return qsTr("How to connect")
        case "disconnect": return qsTr("Disconnect")
        case "in_progress": return qsTr("In progress…")
        default: return ""
        }
    }

    function toneColor(tone) {
        return tone === "success" ? Theme.colorSuccess : Theme.colorWarning
    }

    HScrollView {
        id: smoothScroll1
        SmoothWheelHandler { flickable: smoothScroll1.contentItem }
        anchors.fill: parent
        contentWidth: availableWidth

        ColumnLayout {
            width: parent.width
            anchors.margins: Theme.spaceMd
            spacing: Theme.spaceMd

            // ── header: title + refresh ──
            RowLayout {
                Layout.fillWidth: true
                Layout.margins: Theme.spaceMd
                spacing: Theme.spaceSm

                Label {
                    text: qsTr("Providers")
                    font.bold: true
                    font.pixelSize: Theme.fontHeading
                    color: Theme.colorText
                }

                Item { Layout.fillWidth: true }

                HButton {
                    text: providers.providersLoading ? qsTr("Loading…") : qsTr("Refresh")
                    enabled: !providers.providersLoading
                    activeFocusOnTab: true
                    onClicked: providers.refresh()
                }
            }

            // ── toast ──
            RowLayout {
                Layout.fillWidth: true
                Layout.leftMargin: Theme.spaceMd
                Layout.rightMargin: Theme.spaceMd
                visible: providers.toast !== ""

                Label {
                    Layout.fillWidth: true
                    text: providers.toast
                    color: Theme.colorAccent
                    wrapMode: Text.Wrap
                }

                HButton {
                    text: qsTr("Dismiss")
                    activeFocusOnTab: true
                    onClicked: providers.clearToast()
                }
            }

            // ── OAuth providers ──
            Label {
                Layout.leftMargin: Theme.spaceMd
                text: qsTr("OAuth providers")
                font.bold: true
                color: Theme.colorText
            }

            Loader {
                Layout.fillWidth: true
                Layout.preferredHeight: 140
                active: providers.providersLoading && providers.providerIds.length === 0
                sourceComponent: LoadingState { subtitle: qsTr("Loading providers…") }
            }

            Loader {
                Layout.fillWidth: true
                Layout.preferredHeight: 140
                active: !providers.providersLoading && providers.providersError !== ""
                        && providers.providerIds.length === 0
                sourceComponent: ErrorState {
                    message: providers.providersError
                    onRetry: providers.refresh()
                }
            }

            Loader {
                Layout.fillWidth: true
                Layout.preferredHeight: 140
                active: !providers.providersLoading && providers.providersError === ""
                        && providers.providerIds.length === 0
                sourceComponent: EmptyState {
                    title: qsTr("No OAuth providers")
                    subtitle: qsTr("Configured OAuth providers will appear here. Connect an account to use it from the app.")
                }
            }

            Label {
                Layout.leftMargin: Theme.spaceMd
                Layout.fillWidth: true
                visible: providers.providersError !== "" && providers.providerIds.length > 0
                text: providers.providersError
                color: Theme.colorError
                wrapMode: Text.Wrap
            }

            Repeater {
                model: providers.providerIds.length

                delegate: Rectangle {
                    id: providerRow
                    required property int index

                    readonly property string providerId: providers.providerIds[index]
                    readonly property string action: providers.providerActions[index]
                    readonly property bool acting: providers.actingId === providerId

                    Layout.fillWidth: true
                    Layout.leftMargin: Theme.spaceMd
                    Layout.rightMargin: Theme.spaceMd
                    implicitHeight: providerLayout.implicitHeight + 2 * Theme.spaceSm
                    radius: Theme.radiusSm
                    color: Theme.colorSurface

                    RowLayout {
                        id: providerLayout
                        anchors.fill: parent
                        anchors.margins: Theme.spaceSm
                        spacing: Theme.spaceSm

                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: 0

                            Label {
                                text: providers.providerNames[index]
                                font.bold: true
                                color: Theme.colorText
                            }

                            Label {
                                text: providers.providerStatusLabels[index]
                                color: root.toneColor(providers.providerTones[index])
                                font.pixelSize: Theme.fontSmall
                            }

                            Label {
                                visible: providers.providerSourceLabels[index] !== ""
                                text: qsTr("via %1").arg(providers.providerSourceLabels[index])
                                color: Theme.colorTextDim
                                font.pixelSize: Theme.fontSmall
                            }
                        }

                        // hint (logged in, not disconnectable)
                        Label {
                            visible: providerRow.action === "hint"
                            Layout.fillWidth: true
                            text: providers.providerHints[index]
                            color: Theme.colorTextDim
                            font.pixelSize: Theme.fontSmall
                            wrapMode: Text.Wrap
                        }

                        HButton {
                            visible: providerRow.action === "connect" || providerRow.action === "how_to_connect"
                                     || providerRow.action === "in_progress"
                            enabled: providerRow.action !== "in_progress" && !providers.actingId
                            text: root.actionLabel(providerRow.action)
                            activeFocusOnTab: true
                            onClicked: providers.startFlow(providerRow.providerId)
                        }

                        HButton {
                            visible: providerRow.action === "disconnect"
                            enabled: !providers.actingId
                            text: providerRow.acting ? qsTr("Disconnecting…") : root.actionLabel("disconnect")
                            activeFocusOnTab: true
                            onClicked: {
                                root.pendingDisconnectId = providerRow.providerId
                                root.pendingDisconnectName = providers.providerNames[index]
                                disconnectDialog.open()
                            }
                        }
                    }
                }
            }

            // ── re-auth flow panel ──
            Rectangle {
                id: flowPanel
                visible: root.flowVisible
                Layout.fillWidth: true
                Layout.leftMargin: Theme.spaceMd
                Layout.rightMargin: Theme.spaceMd
                implicitHeight: flowLayout.implicitHeight + 2 * Theme.spaceMd
                radius: Theme.radiusSm
                color: Theme.colorSurface
                border.width: 1
                border.color: Theme.colorBorder

                ColumnLayout {
                    id: flowLayout
                    anchors.fill: parent
                    anchors.margins: Theme.spaceMd
                    spacing: Theme.spaceSm

                    Label {
                        Layout.fillWidth: true
                        text: providers.flowProviderName
                        font.bold: true
                        color: Theme.colorText
                    }

                    // external provider: the CLI command, no network
                    ColumnLayout {
                        visible: providers.flowPhase === "show_cli"
                        Layout.fillWidth: true
                        spacing: Theme.spaceXs

                        Label {
                            Layout.fillWidth: true
                            text: qsTr("This provider is managed by an external CLI. Run the command below on the host, then refresh this list.")
                            wrapMode: Text.Wrap
                            color: Theme.colorText
                        }

                        Label {
                            Layout.fillWidth: true
                            text: providers.flowCliCommand
                            font.family: Theme.fontMonoFamily
                            color: Theme.colorText
                            wrapMode: Text.Wrap
                        }
                    }

                    // pkce: open the browser, paste the code
                    ColumnLayout {
                        visible: providers.flowPhase === "waiting_code"
                        Layout.fillWidth: true
                        spacing: Theme.spaceXs

                        HButton {
                            Layout.fillWidth: true
                            text: qsTr("Open browser to authorize")
                            enabled: providers.flowAuthUrl !== ""
                            activeFocusOnTab: true
                            // The URL was validated as http(s) by the engine.
                            onClicked: Qt.openUrlExternally(providers.flowAuthUrl)
                        }

                        Label {
                            Layout.fillWidth: true
                            text: qsTr("Authorize in the browser, then paste the authorization code (the part before any # separator) below.")
                            wrapMode: Text.Wrap
                            color: Theme.colorTextDim
                            font.pixelSize: Theme.fontSmall
                        }

                        HTextField {
                            id: codeField
                            Layout.fillWidth: true
                            placeholderText: qsTr("Authorization code")
                            text: providers.flowCodeInput
                            activeFocusOnTab: true
                            onTextEdited: providers.setCodeInput(text)
                            onAccepted: providers.submitCode()
                        }
                    }

                    // device_code: show the user code, then wait while polling
                    ColumnLayout {
                        visible: providers.flowPhase === "polling"
                        Layout.fillWidth: true
                        spacing: Theme.spaceXs

                        Label {
                            Layout.fillWidth: true
                            text: qsTr("Enter this code at the verification URL on another device, then wait — this screen polls automatically.")
                            wrapMode: Text.Wrap
                            color: Theme.colorText
                        }

                        Label {
                            text: providers.flowUserCode
                            font.family: Theme.fontMonoFamily
                            font.pixelSize: Theme.fontHeading
                            color: Theme.colorAccent
                        }

                        Label {
                            Layout.fillWidth: true
                            text: providers.flowVerificationUrl
                            font.family: Theme.fontMonoFamily
                            font.pixelSize: Theme.fontSmall
                            color: Theme.colorTextDim
                            wrapMode: Text.WrapAnywhere
                        }

                        Label {
                            visible: providers.flowExpiresText !== ""
                            text: qsTr("Expires in %1").arg(providers.flowExpiresText)
                            color: Theme.colorTextDim
                            font.pixelSize: Theme.fontSmall
                        }

                        Label {
                            visible: providers.flowStatusLabel !== ""
                            text: providers.flowStatusLabel
                            color: Theme.colorTextDim
                            font.pixelSize: Theme.fontSmall
                        }
                    }

                    Label {
                        visible: providers.flowPhase === "done"
                        text: qsTr("OAuth connected successfully.")
                        color: Theme.colorSuccess
                    }

                    Label {
                        visible: providers.flowPhase === "starting"
                        text: qsTr("Starting sign-in…")
                        color: Theme.colorTextDim
                    }

                    Label {
                        Layout.fillWidth: true
                        visible: providers.flowError !== ""
                                 && providers.flowPhase !== "done"
                        text: providers.flowError
                        color: Theme.colorError
                        wrapMode: Text.Wrap
                    }

                    RowLayout {
                        Layout.fillWidth: true
                        spacing: Theme.spaceSm

                        Item { Layout.fillWidth: true }

                        HButton {
                            visible: providers.flowPhase === "waiting_code"
                            text: qsTr("Submit code")
                            activeFocusOnTab: true
                            onClicked: providers.submitCode()
                        }

                        HButton {
                            visible: providers.flowPhase === "waiting_code" || providers.flowPhase === "polling"
                            text: qsTr("Cancel")
                            activeFocusOnTab: true
                            onClicked: providers.cancelFlow()
                        }

                        HButton {
                            visible: providers.flowPhase === "done"
                            text: qsTr("Done")
                            activeFocusOnTab: true
                            onClicked: providers.dismissFlow()
                        }

                        HButton {
                            visible: providers.flowPhase === "error" || providers.flowPhase === "show_cli"
                            text: qsTr("Close")
                            activeFocusOnTab: true
                            onClicked: providers.dismissFlow()
                        }
                    }
                }
            }

            // ── credentials pool ──
            Label {
                Layout.leftMargin: Theme.spaceMd
                Layout.topMargin: Theme.spaceMd
                text: qsTr("Credentials pool")
                font.bold: true
                color: Theme.colorText
            }

            Label {
                Layout.fillWidth: true
                Layout.leftMargin: Theme.spaceMd
                Layout.rightMargin: Theme.spaceMd
                visible: providers.poolError !== ""
                text: providers.poolError
                color: Theme.colorError
                wrapMode: Text.Wrap
            }

            // add form (key typed ONCE; cleared on accept; never re-displayed)
            RowLayout {
                Layout.fillWidth: true
                Layout.leftMargin: Theme.spaceMd
                Layout.rightMargin: Theme.spaceMd
                spacing: Theme.spaceSm

                HTextField {
                    id: providerField
                    Layout.preferredWidth: 140
                    text: "openrouter"
                    placeholderText: qsTr("Provider")
                    activeFocusOnTab: true
                }

                HTextField {
                    id: keyField
                    Layout.fillWidth: true
                    placeholderText: qsTr("API key")
                    echoMode: TextInput.Password
                    activeFocusOnTab: true
                }

                HTextField {
                    id: labelField
                    Layout.preferredWidth: 140
                    placeholderText: qsTr("Label")
                    activeFocusOnTab: true
                }

                HButton {
                    text: providers.poolAdding ? qsTr("Adding…") : qsTr("Add key")
                    enabled: keyField.text.trim() !== "" && !providers.poolAdding
                    activeFocusOnTab: true
                    onClicked: providers.addCredential(providerField.text, keyField.text, labelField.text)
                }
            }

            Loader {
                Layout.fillWidth: true
                Layout.preferredHeight: 120
                active: providers.poolLoading && providers.poolProviders.length === 0
                sourceComponent: LoadingState { subtitle: qsTr("Loading credentials…") }
            }

            Label {
                Layout.leftMargin: Theme.spaceMd
                Layout.fillWidth: true
                visible: !providers.poolLoading && providers.poolProviders.length === 0
                text: qsTr("No pooled credentials. Add one above to enable key rotation.")
                color: Theme.colorTextDim
                wrapMode: Text.Wrap
            }

            Repeater {
                model: providers.poolProviders.length

                delegate: RowLayout {
                    id: poolRow
                    required property int index

                    readonly property bool removable: providers.poolRemovable[index] === "true"

                    Layout.fillWidth: true
                    Layout.leftMargin: Theme.spaceMd
                    Layout.rightMargin: Theme.spaceMd
                    spacing: Theme.spaceSm

                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 0

                        Label {
                            text: providers.poolLabels[index]
                            color: Theme.colorText
                        }

                        RowLayout {
                            spacing: Theme.spaceXs

                            Label {
                                text: providers.poolProviders[index] + " · " + providers.poolPreviews[index]
                                color: Theme.colorTextDim
                                font.pixelSize: Theme.fontSmall
                            }

                            Label {
                                visible: providers.poolStatuses[index] !== ""
                                text: providers.poolStatuses[index]
                                color: ["ok", "valid", "active"].indexOf(providers.poolStatuses[index]) !== -1
                                       ? Theme.colorSuccess
                                       : (["error", "invalid", "expired"].indexOf(providers.poolStatuses[index]) !== -1
                                          ? Theme.colorError : Theme.colorTextDim)
                                font.pixelSize: Theme.fontSmall
                            }
                        }
                    }

                    HButton {
                        visible: poolRow.removable
                        text: qsTr("Remove")
                        activeFocusOnTab: true
                        onClicked: {
                            root.pendingRemoveProvider = providers.poolProviders[index]
                            root.pendingRemoveIndex = parseInt(providers.poolIndexes[index], 10)
                            root.pendingRemoveLabel = providers.poolLabels[index]
                            removeDialog.open()
                        }
                    }
                }
            }

            Item { Layout.preferredHeight: Theme.spaceLg }
        }
    }

    // ── destructive confirmations ──
    HDialog {
        id: disconnectDialog
        modal: true
        anchors.centerIn: Overlay.overlay
        title: qsTr("Disconnect %1").arg(root.pendingDisconnectName)
        standardButtons: Dialog.Ok | Dialog.Cancel

        Label {
            width: 320
            wrapMode: Text.Wrap
            text: qsTr("Disconnect this provider? Hermes will stop using its stored sign-in.")
        }

        onAccepted: providers.disconnect(root.pendingDisconnectId)
    }

    HDialog {
        id: removeDialog
        modal: true
        anchors.centerIn: Overlay.overlay
        title: qsTr("Remove credential")
        standardButtons: Dialog.Ok | Dialog.Cancel

        Label {
            width: 320
            wrapMode: Text.Wrap
            text: qsTr("Remove this pooled API key? The agent will no longer rotate through it.")
        }

        onAccepted: providers.removeCredential(root.pendingRemoveProvider, root.pendingRemoveIndex)
    }
}
