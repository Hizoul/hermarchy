// Card E1.4 logs screen: the gateway log tail over pure REST — server-side
// filter chips (file/level/component/lines), a client-side search over the
// returned lines, the auto-refresh poll and the StateViews-style states.
// ALL state and logic live in the Logs bridge (AGENTS.md: QML is dumb);
// this file only binds properties and forwards commands.
//
// Poll semantics (mobile LogsScreen.kt trace, protocol-notes): the page
// Timer ticks every pollIntervalMs while autoRefresh — page aliveness IS
// the visibility gate (StackView replace destroys the page and with it the
// poll). The Pause toggle holds the AUTO-SCROLL only, exactly mobile's
// pauseScroll; polling continues.
//
// Deltas recorded in protocol-notes: no share/export affordance, no
// pull-to-refresh (ErrorState retry + the poll cover it), no monospace
// font family (theme carries no mono token), no skeleton shimmer (T7
// LoadingState) and no chip check icons (desktop checked styling).
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

import click.mmb2.hermarchy 1.0

Item {
    id: root

    // Page (re)creation: attach the REST transport to the SELECTED profile,
    // first load, arm the poll (mobile LaunchedEffect + LifecycleStartEffect
    // parity).
    Component.onCompleted: {
        logs.activate("")
        logs.refresh()
        logs.startAutoRefresh()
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

    // Mobile pauseScroll: pauses the auto-scroll-to-bottom only — polling
    // keeps running while the page is alive.
    property bool scrollPaused: false
    // Mobile re-anchors only when the item COUNT changes.
    property int anchoredLines: -1

    // One filter chip (mobile FilterChip): tap fires the one set* op the
    // engine reloads on. Desktop styling = the NavRail button shape; no
    // check icons (recorded delta).
    component LogChip: HButton {
        id: chip
        required property string value
        required property string label
        required property string current
        property var apply

        // checkable intentionally NOT set: the checked look is bound ONLY to
        // the engine's filter truth (no local toggle to fight) — a tap on an
        // already-selected chip re-sends its filter, like mobile.
        checked: chip.current === chip.value
        text: chip.label
        activeFocusOnTab: true

        background: Rectangle {
            radius: Theme.radiusSm
            color: chip.checked ? Theme.colorSurfaceSelected
                                : (chip.hovered ? Theme.colorSurfaceHover
                                                : Theme.colorSurface)
            border.width: chip.activeFocus ? 1 : 0
            border.color: Theme.colorAccent
        }

        contentItem: Text {
            text: chip.text
            color: chip.checked ? Theme.colorText : Theme.colorTextDim
            font.pixelSize: Theme.fontSmall
            horizontalAlignment: Text.AlignHCenter
            verticalAlignment: Text.AlignVCenter
        }

        onClicked: if (chip.apply) chip.apply(chip.value)
    }

    ColumnLayout {
        anchors.fill: parent
        spacing: 0

        // ── header: title + live count + pause/resume toggle ──
        RowLayout {
            Layout.fillWidth: true
            Layout.margins: Theme.spaceSm
            spacing: Theme.spaceSm

            Label {
                Layout.fillWidth: true
                text: qsTr("Logs")
                elide: Text.ElideRight
                font.pixelSize: Theme.fontHeading
                font.bold: true
                color: Theme.colorText
            }
            Label {
                text: qsTr("%1 lines · %2").arg(logs.rowLines.length).arg(
                          logs.autoRefresh ? qsTr("polling") : qsTr("poll off"))
                color: logs.autoRefresh ? Theme.colorSuccess : Theme.colorTextDim
                font.pixelSize: Theme.fontSmall
            }
            HToolButton {
                text: root.scrollPaused ? qsTr("Resume") : qsTr("Pause")
                activeFocusOnTab: true
                onClicked: root.scrollPaused = !root.scrollPaused
            }
        }

        // ── client-side search over the server-returned lines (mobile
        // LogsScreen searchPlaceholder; instant, engine-side) ──
        RowLayout {
            Layout.fillWidth: true
            Layout.margins: Theme.spaceSm
            spacing: Theme.spaceSm

            HTextField {
                id: searchField
                Layout.fillWidth: true
                activeFocusOnTab: true
                placeholderText: qsTr("Search logs...")
                // The engine mirrors the query into its property; one-way
                // forward only (idempotent, no two-way binding).
                onTextChanged: logs.setSearch(text)
            }
            HToolButton {
                visible: logs.searchQuery.length > 0
                text: qsTr("Clear")
                activeFocusOnTab: true
                onClicked: {
                    searchField.clear()
                    searchField.forceActiveFocus()
                }
            }
        }

        // ── server-side filter chips (mobile FilterChipRow groups — one
        // tap fires the same set* op and refetches immediately) ──
        RowLayout {
            Layout.fillWidth: true
            Layout.leftMargin: Theme.spaceSm
            Layout.rightMargin: Theme.spaceSm
            spacing: Theme.spaceXs
            Repeater {
                model: ["agent", "errors", "gateway"]
                delegate: LogChip {
                    required property var modelData
                    value: modelData
                    label: modelData === "agent" ? qsTr("Agent")
                         : modelData === "errors" ? qsTr("Errors") : qsTr("Gateway")
                    current: logs.filterFile
                    apply: v => logs.setFilterFile(v)
                }
            }
        }
        RowLayout {
            Layout.fillWidth: true
            Layout.leftMargin: Theme.spaceSm
            Layout.rightMargin: Theme.spaceSm
            spacing: Theme.spaceXs
            Repeater {
                model: ["ALL", "DEBUG", "INFO", "WARNING", "ERROR"]
                delegate: LogChip {
                    required property var modelData
                    value: modelData
                    label: modelData === "ALL" ? qsTr("All")
                         : modelData === "DEBUG" ? qsTr("Debug")
                         : modelData === "INFO" ? qsTr("Info")
                         : modelData === "WARNING" ? qsTr("Warning") : qsTr("Error")
                    current: logs.filterLevel
                    apply: v => logs.setFilterLevel(v)
                }
            }
        }
        RowLayout {
            Layout.fillWidth: true
            Layout.leftMargin: Theme.spaceSm
            Layout.rightMargin: Theme.spaceSm
            spacing: Theme.spaceXs
            Repeater {
                model: ["all", "gateway", "agent", "tools", "cli", "cron"]
                delegate: LogChip {
                    required property var modelData
                    value: modelData
                    label: modelData === "all" ? qsTr("All")
                         : modelData === "gateway" ? qsTr("Gateway")
                         : modelData === "agent" ? qsTr("Agent")
                         : modelData === "tools" ? qsTr("Tools")
                         : modelData === "cli" ? qsTr("CLI") : qsTr("Cron")
                    current: logs.filterComponent
                    apply: v => logs.setFilterComponent(v)
                }
            }
        }
        RowLayout {
            Layout.fillWidth: true
            Layout.leftMargin: Theme.spaceSm
            Layout.rightMargin: Theme.spaceSm
            Layout.bottomMargin: Theme.spaceSm
            spacing: Theme.spaceXs
            Repeater {
                model: ["50", "100", "200", "500"]
                delegate: LogChip {
                    required property var modelData
                    value: modelData
                    label: modelData
                    current: logs.filterLines
                    apply: v => logs.setFilterLines(parseInt(v, 10))
                }
            }
        }

        ErrorState {
            Layout.fillWidth: true
            visible: logs.error.length > 0
            message: logs.error
            // The Connect screen owns re-auth (T7); only a STALE logs
            // credential routes back there (sessions screen parity).
            onRetry: logs.errorAuthStale ? root.gotoScreen("connect") : logs.refresh()
        }

        LoadingState {
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: logs.loading && logs.rowLines.length === 0
                     && logs.error.length === 0
            subtitle: qsTr("Loading logs…")
        }

        EmptyState {
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: !logs.loading && logs.rowLines.length === 0
                     && logs.error.length === 0
            title: qsTr("No logs available")
            subtitle: qsTr("Log output from Hermes will appear here.")
        }

        // ── the tail: wire order kept as-is, newest LAST at the bottom ──
        Flickable {
            SmoothWheelHandler { flickable: listFlickable }
            id: listFlickable
            visible: logs.rowLines.length > 0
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
                    model: logs.rowLines.length

                    // Mobile line rendering (12sp, no wrap) without the
                    // mono family — a fontMono token is theme-card
                    // territory (recorded delta).
                    delegate: Text {
                        required property int index
                        width: listColumn.width
                        text: logs.rowLines[index]
                        color: Theme.colorText
                        font.pixelSize: Theme.fontSmall
                    }
                }

                Item { width: 1; height: Theme.spaceMd }
            }
        }
    }

    // Jump-to-bottom affordance, visible only while scrolling is held
    // (mobile's paused-only FAB — desktop-native placement).
    HToolButton {
        id: jumpBottom
        visible: root.scrollPaused && logs.rowLines.length > 0
        text: qsTr("Scroll to bottom")
        activeFocusOnTab: true
        anchors {
            bottom: parent.bottom
            right: parent.right
            margins: Theme.spaceLg
        }
        background: Rectangle {
            radius: Theme.radiusSm
            color: jumpBottom.hovered ? Theme.colorSurfaceSelected : Theme.colorSurface
            border.width: 1
            border.color: Theme.colorBorder
        }
        onClicked: {
            listFlickable.contentY = Math.max(0,
                listFlickable.contentHeight - listFlickable.height)
        }
    }

    // Auto-scroll-to-bottom when new lines arrive — the count-keyed mobile
    // semantics (LaunchedEffect(filteredLogs.size)); a held scroll never
    // re-anchors. Qt.callLater lands after the layout pass so
    // contentHeight is the fresh one.
    Connections {
        target: logs
        function onLogsChanged() {
            if (root.scrollPaused)
                return
            if (logs.rowLines.length === root.anchoredLines)
                return
            root.anchoredLines = logs.rowLines.length
            Qt.callLater(function() {
                listFlickable.contentY = Math.max(0,
                    listFlickable.contentHeight - listFlickable.height)
            })
        }
    }

    // ── the auto-refresh poll (mobile startAutoRefresh/stopAutoRefresh) ──
    // Interval from the bridge (engine single truth); RUNNING = the
    // autoRefresh flag armed by the page — page aliveness gates the Timer.
    Timer {
        interval: logs.pollIntervalMs
        running: logs.autoRefresh
        repeat: true
        onTriggered: logs.refresh()
    }
}