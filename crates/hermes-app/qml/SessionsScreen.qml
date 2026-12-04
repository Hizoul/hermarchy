// Card E1.2 sessions screen: the live gateway session list (sessions.rowIds
// parallel arrays rendered by a Repeater — the locked bridge rendering
// pattern), client-side search filter, live-status chips, and the OPEN →
// chat handoff. ALL state and logic live in the Sessions bridge (AGENTS.md:
// QML is dumb); this file only binds properties and forwards commands.
//
// The handoff is the Chat bridge's EXISTING openSession invokable with the
// chosen STORED row id (one resume wire — protocol-notes); navigation is
// the ChatScreen gotoConnect pattern over shell.screenIds.
//
// Ported row subset (mobile parity, protocol-notes): display title,
// whitespace-flattened preview, started-at age (60 s retick), message
// count, source label, live chip. Mobile's section tabs/filter chips/bulk
// actions/dialogs are deliberately dropped — recorded deltas.
//
// StateViews semantics (T7 port): Loading while the first page loads,
// ErrorState with retry, EmptyState copy from mobile strings.xml.
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

import click.mmb2.hermarchy 1.0

Item {
    id: root

    // Page (re)creation: attach to the SELECTED connection profile ("")
    // like the chat page does, then load the fresh list (mobile
    // LaunchedEffect loadSessions parity).
    Component.onCompleted: {
        sessions.activate("")
        sessions.refresh()
    }

    // Navigation through the registry table (ChatScreen pattern).
    function gotoScreen(screenId) {
        for (var i = 0; i < shell.screenIds.length; ++i) {
            if (shell.screenIds[i] === screenId) {
                shell.navTo(i)
                return
            }
        }
    }

    // The OPEN action: reuse the chat bridge's existing resume invokable
    // with the row's STORED session id, then show the chat.
    function openRow(index) {
        chat.openSession(sessions.rowIds[index])
        gotoScreen("chat")
    }

    ColumnLayout {
        anchors.fill: parent
        spacing: 0

        // ── header: title + gateway chip ──
        RowLayout {
            Layout.fillWidth: true
            Layout.margins: Theme.spaceSm
            spacing: Theme.spaceSm

            Label {
                Layout.fillWidth: true
                text: qsTr("Sessions")
                elide: Text.ElideRight
                font.pixelSize: Theme.fontHeading
                font.bold: true
                color: Theme.colorText
            }
            Label {
                text: sessions.searchQuery.length > 0
                      ? qsTr("%1 · filtered").arg(sessions.rowIds.length)
                      : qsTr("%1 · %2").arg(sessions.rowIds.length).arg(sessions.gatewayLabel)
                color: sessions.gatewayLabel === "connected" ? Theme.colorSuccess : Theme.colorTextDim
                font.pixelSize: Theme.fontSmall
            }
        }

        // ── search filter (client-side; mobile search placeholder copy) ──
        RowLayout {
            Layout.fillWidth: true
            Layout.margins: Theme.spaceSm
            spacing: Theme.spaceSm

            HTextField {
                id: searchField
                Layout.fillWidth: true
                activeFocusOnTab: true
                placeholderText: qsTr("Search sessions…")
                // The engine mirrors the query into its property; no two-way
                // text binding (idempotent, one-way forward only).
                onTextChanged: sessions.setSearch(text)
            }
            HToolButton {
                visible: sessions.searchQuery.length > 0
                text: qsTr("Clear")
                activeFocusOnTab: true
                onClicked: {
                    searchField.clear()
                    searchField.forceActiveFocus()
                }
            }
        }

        ErrorState {
            Layout.fillWidth: true
            visible: sessions.error.length > 0
            message: sessions.error
            // The connect screen owns re-auth (T7); only a STALE sessions
            // credential routes back there (chat screen parity).
            onRetry: sessions.errorAuthStale ? root.gotoScreen("connect") : sessions.refresh()
        }

        LoadingState {
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: sessions.loading && sessions.rowIds.length === 0
                     && sessions.error.length === 0
            subtitle: qsTr("Loading sessions…")
        }

        EmptyState {
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: !sessions.loading && sessions.rowIds.length === 0
                     && sessions.error.length === 0
            title: qsTr("No history")
            subtitle: qsTr("Previous chat sessions from Hermes will appear here.")
        }

        // ── the list: Repeater over the parallel row arrays ──
        Flickable {
            SmoothWheelHandler { flickable: listFlickable }
            id: listFlickable
            visible: sessions.rowIds.length > 0 || sessions.loadingMore
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            contentWidth: width
            contentHeight: listColumn.height

            Column {
                id: listColumn
                x: Theme.spaceSm
                width: listFlickable.width - 2 * Theme.spaceSm
                spacing: Theme.spaceXs

                Repeater {
                    model: sessions.rowIds.length

                    delegate: Rectangle {
                        id: sessionCard
                        required property int index
                        readonly property string themedChipSlot: sessions.chipSlots[index]

                        width: listColumn.width
                        implicitHeight: cardRow.implicitHeight + 2 * Theme.spaceSm
                        radius: Theme.radiusSm
                        color: sessionCardMouse.held ? Theme.colorSurfaceSelected
                                                     : (sessionCardMouse.hovered ? Theme.colorSurfaceHover
                                                                                 : Theme.colorSurface)
                        // Live rows get a status-tinted border (mobile
                        // SessionCard border semantics, chip subset).
                        border.width: themedChipSlot !== "" ? 2 : 0
                        border.color: themedChipSlot === "success" ? Theme.colorSuccess
                                    : themedChipSlot === "warning" ? Theme.colorWarning
                                    : Theme.colorBorder

                        MouseArea {
                            id: sessionCardMouse
                            property bool held: false
                            property bool hovered: false

                            anchors.fill: parent
                            cursorShape: Qt.PointingHandCursor
                            hoverEnabled: true
                            onClicked: root.openRow(sessionCard.index)
                            onEntered: hovered = true
                            onExited: hovered = false
                        }

                        RowLayout {
                            id: cardRow
                            x: Theme.spaceSm
                            width: sessionCard.width - 2 * Theme.spaceSm
                            y: Theme.spaceSm
                            spacing: Theme.spaceXs

                            ColumnLayout {
                                Layout.fillWidth: true
                                spacing: 0

                                Text {
                                    Layout.fillWidth: true
                                    text: sessions.rowTitles[sessionCard.index]
                                    elide: Text.ElideRight
                                    font.pixelSize: Theme.fontDefault
                                    font.bold: true
                                    color: Theme.colorText
                                }
                                Text {
                                    Layout.fillWidth: true
                                    visible: sessions.rowPreviews[sessionCard.index].length > 0
                                    text: sessions.rowPreviews[sessionCard.index]
                                    elide: Text.ElideRight
                                    font.pixelSize: Theme.fontSmall
                                    color: Theme.colorTextDim
                                }
                                Text {
                                    Layout.fillWidth: true
                                    text: sessions.rowAges[sessionCard.index].length > 0
                                          ? qsTr("%1 · %2 · %3").arg(
                                                sessions.rowAges[sessionCard.index]).arg(
                                                sessions.rowSources[sessionCard.index]).arg(
                                                sessions.rowCounts[sessionCard.index])
                                          : sessions.rowSources[sessionCard.index]
                                    elide: Text.ElideRight
                                    font.pixelSize: Theme.fontSmall
                                    color: Theme.colorTextDim
                                }
                            }

                            // The live chip (mobile
                            // SessionLiveStatusIndicator copy + status
                            // colors; "" = no chip).
                            Label {
                                visible: sessions.rowChips[sessionCard.index].length > 0
                                text: sessions.rowChips[sessionCard.index]
                                font.pixelSize: Theme.fontSmall
                                color: sessionCard.themedChipSlot === "success"
                                       ? Theme.colorSuccess : Theme.colorWarning
                            }

                            // Live subagent / background badges (mobile
                            // SessionLiveWorkIndicator, #387): neutral
                            // information pills; the engine's "" hides one.
                            Rectangle {
                                id: subagentBadge
                                visible: sessions.rowSubagents[sessionCard.index].length > 0
                                Layout.alignment: Qt.AlignVCenter
                                implicitWidth: subagentBadgeText.implicitWidth + 2 * Theme.spaceXs
                                implicitHeight: subagentBadgeText.implicitHeight + Theme.spaceXs
                                radius: Theme.radiusSm
                                color: Theme.colorSurfaceHover
                                Label {
                                    id: subagentBadgeText
                                    anchors.centerIn: parent
                                    text: sessions.rowSubagents[sessionCard.index]
                                    font.pixelSize: Theme.fontSmall
                                    color: Theme.colorTextDim
                                }
                            }
                            Rectangle {
                                id: backgroundBadge
                                visible: sessions.rowBackground[sessionCard.index].length > 0
                                Layout.alignment: Qt.AlignVCenter
                                implicitWidth: backgroundBadgeText.implicitWidth + 2 * Theme.spaceXs
                                implicitHeight: backgroundBadgeText.implicitHeight + Theme.spaceXs
                                radius: Theme.radiusSm
                                color: Theme.colorSurfaceHover
                                Label {
                                    id: backgroundBadgeText
                                    anchors.centerIn: parent
                                    text: sessions.rowBackground[sessionCard.index]
                                    font.pixelSize: Theme.fontSmall
                                    color: Theme.colorTextDim
                                }
                            }
                        }
                    }
                }

                // Load-more footer (mobile "Load more sessions…" copy): a
                // full page grew the window; this re-fetches at the 200 cap.
                Label {
                    visible: sessions.hasMore
                    text: sessions.loadingMore ? qsTr("Loading…") : qsTr("Load more sessions…")
                    font.pixelSize: Theme.fontSmall
                    color: Theme.colorAccent

                    TapHandler {
                        onTapped: sessions.showMore()
                    }
                }

                Item { width: 1; height: Theme.spaceMd }
            }
        }
    }

    // Registry shortcut `sessions.focus_search` — the search field
    // takes focus (chat focus_composer pattern).
    Connections {
        target: shell
        function onSearchFocusRequested() {
            searchField.forceActiveFocus()
        }
    }

    // One clock for every row's age (mobile AGE_TICK_MS): the labels
    // re-render through the engine (single truth) on each minute boundary.
    Timer {
        interval: 60000
        running: true
        repeat: true
        onTriggered: sessions.tickAges()
    }
}