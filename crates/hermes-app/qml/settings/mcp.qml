// Mobile #419 MCP servers section: the configured servers as cards, each with
// the backend's runtime status and a needs-sign-in marker. Port of the
// mobile McpServersScreen / ServerCard status semantics, NOT the Compose
// shapes. ALL state lives in the Mcp bridge (`mcp_bridge.rs`); this file only
// binds the JSON snapshot and forwards commands (AGENTS.md: QML is dumb).
// Theme tokens only.
//
// Read-only by design: add, test, delete and OAuth sign-in are follow-up
// cards. The sign-in action therefore is shown as a marker, not a button.
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

import click.mmb2.hermarchy 1.0

Item {
    id: root

    Component.onCompleted: {
        root.syncFromBridge()
        mcp.activate("")
        mcp.refresh()
    }

    // Parsed server cards. Re-assigned only when the JSON text changed, so
    // the Repeater is not rebuilt (and focus dropped) on every snapshot.
    property var servers: []
    property string _cachedJson: ""

    function syncFromBridge() {
        if (mcp.serversJson !== _cachedJson) {
            _cachedJson = mcp.serversJson
            let parsed = []
            try { parsed = JSON.parse(mcp.serversJson) } catch (e) { parsed = [] }
            servers = parsed
        }
    }

    Connections {
        target: mcp
        function onMcpChanged() { root.syncFromBridge() }
    }

    function stateLabel(key) {
        switch (key) {
        case "connected": return qsTr("Connected")
        case "connecting": return qsTr("Connecting")
        case "failed": return qsTr("Failed")
        case "disabled": return qsTr("Disabled")
        case "not_connected": return qsTr("Not connected")
        case "needs_auth": return qsTr("Needs sign-in")
        default: return qsTr("Status unknown")
        }
    }

    function toneColor(tone) {
        switch (tone) {
        case "success": return Theme.colorSuccess
        case "warning": return Theme.colorWarning
        case "error": return Theme.colorError
        default: return Theme.colorTextDim
        }
    }

    function detailLine(card) {
        const parts = []
        if (card.transport) parts.push(card.transport)
        if (card.tools !== null && card.tools !== undefined)
            parts.push(qsTr("%1 tools").arg(card.tools))
        if (card.plugin) parts.push(qsTr("plugin: %1").arg(card.plugin))
        else if (card.source) parts.push(card.source)
        if (!card.enabled) parts.push(qsTr("switched off in config"))
        return parts.join(" • ")
    }

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: Theme.spaceMd
        spacing: Theme.spaceSm

        // ── header: title + refresh ──
        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.spaceSm

            Label {
                text: qsTr("MCP servers")
                font.bold: true
                font.pixelSize: Theme.fontHeading
                color: Theme.colorText
            }

            Item { Layout.fillWidth: true }

            HButton {
                text: mcp.loading ? qsTr("Refreshing…") : qsTr("Refresh")
                enabled: !mcp.loading
                activeFocusOnTab: true
                onClicked: mcp.refresh()
            }
        }

        Label {
            Layout.fillWidth: true
            text: qsTr("Configured servers with the gateway's cached runtime status. Nothing here connects or starts sign-in.")
            color: Theme.colorTextDim
            font.pixelSize: Theme.fontSmall
            wrapMode: Text.Wrap
        }

        Label {
            Layout.fillWidth: true
            visible: mcp.error !== ""
            text: mcp.error
            color: Theme.colorError
            wrapMode: Text.Wrap
        }

        Label {
            Layout.fillWidth: true
            visible: mcp.runtimeError !== ""
            text: qsTr("Runtime status unavailable. Showing configured state only.")
                  + (mcp.runtimeError !== "" ? "\n" + mcp.runtimeError : "")
            color: Theme.colorWarning
            font.pixelSize: Theme.fontSmall
            wrapMode: Text.Wrap
        }

        Label {
            Layout.fillWidth: true
            visible: root.servers.length === 0
            text: mcp.loading ? qsTr("Loading MCP servers…")
                              : qsTr("No MCP servers configured.")
            color: Theme.colorTextDim
            wrapMode: Text.Wrap
        }

        // ── server cards ──
        HScrollView {
            id: smoothScroll1
            SmoothWheelHandler { flickable: smoothScroll1.contentItem }
            Layout.fillWidth: true
            Layout.fillHeight: true
            contentWidth: availableWidth
            clip: true
            visible: root.servers.length > 0

            ColumnLayout {
                width: parent.width
                spacing: Theme.spaceSm

                Repeater {
                    model: root.servers

                    delegate: Rectangle {
                        id: card
                        required property var modelData

                        Layout.fillWidth: true
                        implicitHeight: cardCol.implicitHeight + 2 * Theme.spaceMd
                        color: Theme.colorSurface
                        radius: Theme.radiusSm
                        border.color: Theme.colorBorder

                        ColumnLayout {
                            id: cardCol
                            anchors.fill: parent
                            anchors.margins: Theme.spaceMd
                            spacing: Theme.spaceXs

                            RowLayout {
                                Layout.fillWidth: true
                                spacing: Theme.spaceSm

                                Label {
                                    text: card.modelData.name
                                    font.bold: true
                                    color: Theme.colorText
                                    elide: Text.ElideRight
                                    Layout.maximumWidth: card.width * 0.5
                                }

                                // runtime status badge
                                Label {
                                    text: root.stateLabel(card.modelData.state)
                                    color: root.toneColor(card.modelData.tone)
                                    font.pixelSize: Theme.fontSmall
                                }

                                // needs_auth marker (backend parked the server on a rejected credential)
                                Rectangle {
                                    visible: card.modelData.needs_auth
                                    implicitWidth: authLabel.implicitWidth + 2 * Theme.spaceXs
                                    implicitHeight: authLabel.implicitHeight + Theme.spaceXs
                                    radius: Theme.radiusSm
                                    color: "transparent"
                                    border.color: Theme.colorWarning

                                    Label {
                                        id: authLabel
                                        anchors.centerIn: parent
                                        text: qsTr("needs_auth")
                                        color: Theme.colorWarning
                                        font.pixelSize: Theme.fontSmall
                                    }
                                }

                                Item { Layout.fillWidth: true }
                            }

                            Label {
                                Layout.fillWidth: true
                                visible: root.detailLine(card.modelData) !== ""
                                text: root.detailLine(card.modelData)
                                color: Theme.colorTextDim
                                font.pixelSize: Theme.fontSmall
                                wrapMode: Text.Wrap
                            }

                            Label {
                                Layout.fillWidth: true
                                visible: card.modelData.error !== ""
                                text: card.modelData.error
                                color: Theme.colorError
                                font.pixelSize: Theme.fontSmall
                                wrapMode: Text.Wrap
                            }

                            Label {
                                Layout.fillWidth: true
                                visible: card.modelData.needs_auth
                                text: qsTr("The gateway reports this server needs sign-in. Starting sign-in from this screen is not available yet.")
                                color: Theme.colorTextDim
                                font.pixelSize: Theme.fontSmall
                                wrapMode: Text.Wrap
                            }
                        }
                    }
                }
            }
        }
    }
}
