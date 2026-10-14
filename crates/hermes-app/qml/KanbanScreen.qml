// Card E2.4 kanban screen: the mobile Kanban board surface (view only) —
// boards switcher, the board snapshot as columns/cards, and the sync-status
// chip. ALL state and logic live in the Kanban bridge (AGENTS.md: QML is
// dumb); this file only binds parallel properties and forwards commands.
// Colors come exclusively from the Theme singleton tokens.
//
// The live events tail + debounced reload + 60 s backstop are ENGINE-side
// (the events socket + coordinator in kanban.rs); this page adds no
// refresh mechanics beyond the retry/manual refresh op. Task detail/
// unblock/comment is E2.5's card — no task affordance here (recorded
// delta: mobile's search bar, filter sheet, create/multi-select/board
// menu and the runtime elapsed/stale cues stay unported).
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

import com.m57.rustyhermes 1.0

Item {
    id: root

    // Page (re)creation: attach the REST+tail transports to the SELECTED
    // profile ("") like the cron page, then run the boards flow (mobile
    // LaunchedEffect loadBoards parity).
    Component.onCompleted: {
        kanban.activate("")
        kanban.refresh()
    }

    // Navigation through the registry table (CronScreen pattern).
    function gotoScreen(screenId) {
        for (var i = 0; i < shell.screenIds.length; ++i) {
            if (shell.screenIds[i] === screenId) {
                shell.navTo(i)
                return
            }
        }
    }

    // ── the E2.5 drill-in: a StackView INSIDE the kanban surface (NOT a
    // SCREENS-table entry — the table stays at 6; no shortcuts/shell
    // placement). Cards push the detail page; Esc / the Back affordance
    // pops back to the board (the detail page owns the Esc key). ──
    // The two-arg push form (component, properties-as-initial-values) —
    // the object form ({item, properties}) silently fails to push on this
    // Qt, and a REQUIRED property would destroy the incubated item, so the
    // page takes taskId as a plain property and backRequested rides the
    // Connections below.
    function openTaskDetail(taskId) {
        drill.push(taskDetailComponent, {taskId: taskId})
        root.boardRefocus()
    }

    function popDetail() {
        drill.pop()
        kanban.closeDetail()
        root.boardRefocus()
    }

    function boardRefocus() {
        // The focus stays inside the surface after a push/pop (main.qml's
        // key-sink handback convention, page-local). At depth 0 the board
        // has no forced focus — harmless.
        if (drill.currentItem)
            drill.currentItem.forceActiveFocus()
    }

    Component {
        id: taskDetailComponent
        KanbanTaskDetail {}
    }

    // The stack rides OVER the intact board (no initialItem): it renders
    // nothing at depth 0, covers it while a detail is pushed, and pops to
    // reveal the board untouched (one writer to board state — its own
    // snapshot only; the engine keeps board state in one place).
    StackView {
        id: drill
        anchors.fill: parent
        // The board IS the stack's base (Quint-rule: a stack can never pop
        // its only item — the base must exist for pop() to return to) —
        // the drill-in detail pushes on top and pops back to the board.
        initialItem: boardPage
        // Zero-length transitions: under an invisible/offscreen window the
        // enter animation never delivers frames, which would leave the
        // stack BUSY forever (pop() no-ops while busy). The desktop
        // drill-in swaps instantly — a deliberately static drill-in.
        pushEnter: Transition {}
        pushExit: Transition {}
        popEnter: Transition {}
        popExit: Transition {}
        replaceEnter: Transition {}
        replaceExit: Transition {}
    }

    // The pushed page's back path (Esc / the Back affordance): connected
    // to whichever page is current — the board page has no backRequested,
    // the drill-in detail owns it.
    Connections {
        target: drill.currentItem
        function onBackRequested() { root.popDetail() }
    }

    // The smoke's drill-in assertions (KanbanSmoke) read + drive these.
    readonly property int drillDepth: drill.depth
    readonly property bool drillBusy: drill.busy
    readonly property var detailPage: drill.currentItem

    // The sync chip's slot token maps to the theme status colors (mobile
    // LiveStatusPill with the coordinator's full status set — the card
    // mandates the superset).
    component SyncChip: Row {
        id: chipRoot
        required property string text
        required property string slot
        spacing: Theme.spaceXs / 2

        Rectangle {
            width: 6
            height: 6
            radius: 3
            anchors.verticalCenter: parent.verticalCenter
            color: chipRoot.slot === "success" ? Theme.colorSuccess
                 : chipRoot.slot === "info" ? Theme.colorInfo
                 : chipRoot.slot === "error" ? Theme.colorError
                 : Theme.colorNeutral
        }
        Label {
            anchors.verticalCenter: parent.verticalCenter
            text: chipRoot.text
            font.pixelSize: Theme.fontSmall
            color: chipRoot.slot === "success" ? Theme.colorSuccess
                 : chipRoot.slot === "info" ? Theme.colorInfo
                 : chipRoot.slot === "error" ? Theme.colorError
                 : Theme.colorTextDim
        }
    }

    // The status/status-dot tone by slot token (card + column dot).
    component StatusDot: Rectangle {
        required property string slot

        width: 6
        height: 6
        radius: 3
        color: slot === "success" ? Theme.colorSuccess
             : slot === "info" ? Theme.colorInfo
             : slot === "error" ? Theme.colorError
             : slot === "warning" ? Theme.colorWarning
             : Theme.colorNeutral
    }

    // One board tab / affordance (NavRail/CronScreen focus-ring shape).
    component TabAction: ToolButton {
        id: actionRoot

        activeFocusOnTab: true

        background: Rectangle {
            radius: Theme.radiusSm
            color: actionRoot.hovered || actionRoot.activeFocus
                   ? Theme.colorSurfaceSelected : Theme.colorSurface
            border.width: actionRoot.activeFocus ? 1 : 0
            border.color: Theme.colorAccent
        }
    }

    ColumnLayout {
        id: boardPage
        spacing: 0

        // ── header: title + sync chip + refresh ──
        RowLayout {
            Layout.fillWidth: true
            Layout.margins: Theme.spaceSm
            spacing: Theme.spaceSm

            Label {
                Layout.fillWidth: true
                text: qsTr("Kanban")
                elide: Text.ElideRight
                font.pixelSize: Theme.fontHeading
                font.bold: true
                color: Theme.colorText
            }
            SyncChip {
                text: kanban.syncStatus
                slot: kanban.syncSlot
            }
            ToolButton {
                text: qsTr("Refresh")
                activeFocusOnTab: true
                onClicked: kanban.refresh()
            }
        }

        // ── error surface (the reconcile note lands here; a STALE
        // credential routes back to the Connect screen) ──
        ErrorState {
            Layout.fillWidth: true
            visible: kanban.error.length > 0
            message: kanban.error
            onRetry: kanban.errorAuthStale ? root.gotoScreen("connect") : kanban.refresh()
        }

        LoadingState {
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: kanban.loading && kanban.colNames.length === 0
                     && kanban.error.length === 0
            subtitle: qsTr("Loading kanban board…")
        }

        EmptyState {
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: !kanban.loading && kanban.selectedBoardId.length === 0
                     && kanban.error.length === 0
            title: qsTr("No boards found.")
            subtitle: qsTr("Hermes kanban boards will appear here.")
        }

        // ── boards switcher (mobile tab row, displayName per tab) ──
        Row {
            id: boardTabs
            visible: kanban.boardLabels.length > 0
            Layout.fillWidth: true
            Layout.leftMargin: Theme.spaceSm
            Layout.rightMargin: Theme.spaceSm
            spacing: Theme.spaceXs

            Repeater {
                model: kanban.boardLabels.length

                delegate: TabAction {
                    id: boardTab
                    required property int index

                    // The parallel array's selected flag ("true"/"false").
                    readonly property bool active: kanban.boardSelected[boardTab.index]
                                                   === "true"

                    contentItem: Text {
                        text: kanban.boardLabels[boardTab.index]
                        color: boardTab.active ? Theme.colorText : Theme.colorTextDim
                        font.pixelSize: Theme.fontSmall
                        font.bold: boardTab.active
                        horizontalAlignment: Text.AlignHCenter
                        verticalAlignment: Text.AlignVCenter
                    }

                    onClicked: kanban.selectBoard(kanban.boardIds[boardTab.index])
                }
            }
        }

        Label {
            visible: kanban.selectedBoardId.length > 0
                     && kanban.colNames.length === 0
            Layout.fillWidth: true
            horizontalAlignment: Text.AlignHCenter
            text: qsTr("No columns found for this board.")
            color: Theme.colorTextDim
        }

        // ── the columns (mobile LazyRow wire order) + their cards ──
        // The engine flattens the VISIBLE cards (collapse applied) and
        // carries each column's start offset within that flat list, so a
        // collapsed middle column hides only its own cards.
        Flickable {
            id: columnsFlickable
            visible: kanban.selectedBoardId.length > 0
                     && kanban.colNames.length > 0
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            contentWidth: columnsRow.width
            contentHeight: height

            Row {
                id: columnsRow
                x: Theme.spaceSm
                y: Theme.spaceXs
                spacing: Theme.spaceMd

                Repeater {
                    model: kanban.colNames.length

                    delegate: ColumnLayout {
                        id: colDelegate
                        required property int index

                        readonly property int colIndex: colDelegate.index
                        readonly property bool collapsed:
                            kanban.colCollapsed[colDelegate.colIndex] === "true"

                        width: 280
                        spacing: Theme.spaceXs

                        // ── collapsed rail (status dot + count + 3-letter
                        // label + expand affordance, mobile rail shape) ──
                        Rectangle {
                            visible: colDelegate.collapsed
                            Layout.preferredWidth: 56
                            Layout.fillHeight: true
                            radius: Theme.radiusSm
                            color: Theme.colorSurface
                            border.width: 1
                            border.color: Theme.colorBorder

                            ColumnLayout {
                                anchors.fill: parent
                                anchors.topMargin: Theme.spaceSm
                                spacing: Theme.spaceXs

                                StatusDot {
                                    slot: kanban.colSlots[colDelegate.colIndex]
                                    Layout.alignment: Qt.AlignHCenter
                                }
                                Label {
                                    text: kanban.colCounts[colDelegate.colIndex]
                                    Layout.alignment: Qt.AlignHCenter
                                    font.pixelSize: Theme.fontSmall
                                    font.bold: true
                                    color: Theme.colorText
                                }
                                Label {
                                    text: kanban.colNames[colDelegate.colIndex]
                                          .slice(0, 3).toUpperCase()
                                    Layout.alignment: Qt.AlignHCenter
                                    font.pixelSize: Theme.fontSmall
                                    color: Theme.colorTextDim
                                }
                                Item { Layout.fillHeight: true }
                                ToolButton {
                                    text: qsTr(">")
                                    activeFocusOnTab: true
                                    Layout.alignment: Qt.AlignHCenter
                                    onClicked: kanban.toggleCollapse(
                                        kanban.colNames[colDelegate.colIndex])
                                }
                            }
                        }

                        // ── open column: header + its cards ──
                        ColumnLayout {
                            visible: !colDelegate.collapsed
                            Layout.fillWidth: true
                            Layout.fillHeight: true
                            spacing: Theme.spaceXs

                            RowLayout {
                                Layout.fillWidth: true
                                spacing: Theme.spaceXs

                                Label {
                                    Layout.fillWidth: true
                                    text: kanban.colHeaders[colDelegate.colIndex]
                                    elide: Text.ElideRight
                                    font.pixelSize: Theme.fontDefault
                                    font.bold: true
                                    color: Theme.colorText
                                }
                                ToolButton {
                                    text: qsTr("<")
                                    activeFocusOnTab: true
                                    onClicked: kanban.toggleCollapse(
                                        kanban.colNames[colDelegate.colIndex])
                                }
                            }

                            Label {
                                visible: kanban.colCounts[colDelegate.colIndex] === "0"
                                Layout.fillWidth: true
                                text: qsTr("No tasks")
                                color: Theme.colorTextDim
                                font.pixelSize: Theme.fontSmall
                                horizontalAlignment: Text.AlignHCenter
                            }

                            Flickable {
                                Layout.fillWidth: true
                                Layout.fillHeight: true
                                clip: true
                                contentWidth: width
                                contentHeight: colCards.height

                                Column {
                                    id: colCards
                                    width: columnsFlickable.width
                                           - 2 * Theme.spaceSm
                                    spacing: Theme.spaceXs

                                    Repeater {
                                        // Visible cards of THIS column:
                                        // the engine's per-column count.
                                        model: Number(kanban.colVisible[colDelegate.colIndex])

                                        // The card's flat index = the
                                        // column's start + the local one.
                                        delegate: Rectangle {
                                            id: cardDelegate
                                            required property int index

                                            readonly property int flatIndex:
                                                Number(kanban.colStarts[colDelegate.colIndex])
                                                + cardDelegate.index

                                            width: parent.width
                                            height: cardCol.implicitHeight
                                                    + 2 * Theme.spaceSm
                                            radius: Theme.radiusSm
                                            color: Theme.colorSurface
                                            border.width: 1
                                            border.color: Theme.colorBorder

                                            // The card affordance: tap opens
                                            // the drill-in detail (mobile
                                            // card tap parity).
                                            MouseArea {
                                                anchors.fill: parent
                                                cursorShape: Qt.PointingHandCursor
                                                onClicked: root.openTaskDetail(
                                                    kanban.cardIds[
                                                        cardDelegate.flatIndex])
                                            }

                                            ColumnLayout {
                                                id: cardCol
                                                x: Theme.spaceSm
                                                width: cardDelegate.width
                                                       - 2 * Theme.spaceSm
                                                y: Theme.spaceSm
                                                spacing: Theme.spaceXs

                                                // ── status dot + status +
                                                // the short id cue ──
                                                RowLayout {
                                                    Layout.fillWidth: true
                                                    spacing: Theme.spaceXs

                                                    StatusDot {
                                                        slot: kanban.cardStatusSlots[
                                                                  cardDelegate.flatIndex]
                                                    }
                                                    Label {
                                                        text: kanban.cardStatuses[
                                                                  cardDelegate.flatIndex]
                                                        font.pixelSize: Theme.fontSmall
                                                        font.bold: true
                                                        color: kanban.cardStatusSlots[
                                                                   cardDelegate.flatIndex]
                                                               === "success"
                                                               ? Theme.colorSuccess
                                                               : kanban.cardStatusSlots[
                                                                   cardDelegate.flatIndex]
                                                               === "info"
                                                               ? Theme.colorInfo
                                                               : kanban.cardStatusSlots[
                                                                   cardDelegate.flatIndex]
                                                               === "error"
                                                               ? Theme.colorError
                                                               : Theme.colorWarning
                                                    }
                                                    Item {
                                                        Layout.fillWidth: true
                                                        height: 1
                                                    }
                                                    Label {
                                                        // `#<id6>` monospace (mobile).
                                                        text: "#" + kanban.cardShortIds[
                                                                  cardDelegate.flatIndex]
                                                        font.pixelSize: Theme.fontSmall
                                                        color: Theme.colorTextDim
                                                    }
                                                }

                                                // ── title ──
                                                Label {
                                                    Layout.fillWidth: true
                                                    text: kanban.cardTitles[
                                                              cardDelegate.flatIndex]
                                                    elide: Text.ElideRight
                                                    wrapMode: Text.NoWrap
                                                    font.pixelSize: Theme.fontDefault
                                                    font.bold: true
                                                    color: Theme.colorText
                                                }

                                                // ── summary (latest ?: body) ──
                                                Label {
                                                    Layout.fillWidth: true
                                                    visible: kanban.cardSummaries[
                                                                 cardDelegate.flatIndex].length > 0
                                                    text: kanban.cardSummaries[
                                                              cardDelegate.flatIndex]
                                                    elide: Text.ElideRight
                                                    font.pixelSize: Theme.fontSmall
                                                    color: Theme.colorTextDim
                                                }

                                                // ── footer: assignee + counts ──
                                                RowLayout {
                                                    Layout.fillWidth: true
                                                    spacing: Theme.spaceXs

                                                    Label {
                                                        visible: kanban.cardAssignees[
                                                                     cardDelegate.flatIndex].length > 0
                                                        text: kanban.cardAssignees[
                                                                  cardDelegate.flatIndex]
                                                        elide: Text.ElideRight
                                                        font.pixelSize: Theme.fontSmall
                                                        color: Theme.colorTextDim
                                                    }
                                                    Item {
                                                        Layout.fillWidth: true
                                                        height: 1
                                                    }
                                                    Label {
                                                        visible: kanban.cardPriorities[
                                                                     cardDelegate.flatIndex].length > 0
                                                        text: kanban.cardPriorities[
                                                                  cardDelegate.flatIndex]
                                                        font.pixelSize: Theme.fontSmall
                                                        color: Theme.colorWarning
                                                    }
                                                    Label {
                                                        visible: kanban.cardProgresses[
                                                                     cardDelegate.flatIndex].length > 0
                                                        text: kanban.cardProgresses[
                                                                  cardDelegate.flatIndex]
                                                        font.pixelSize: Theme.fontSmall
                                                        color: Theme.colorTextDim
                                                    }
                                                    Label {
                                                        visible: kanban.cardComments[
                                                                     cardDelegate.flatIndex].length > 0
                                                        text: kanban.cardComments[
                                                                  cardDelegate.flatIndex]
                                                        font.pixelSize: Theme.fontSmall
                                                        color: Theme.colorTextDim
                                                    }
                                                    Label {
                                                        visible: kanban.cardLinks[
                                                                     cardDelegate.flatIndex].length > 0
                                                        text: kanban.cardLinks[
                                                                  cardDelegate.flatIndex]
                                                        font.pixelSize: Theme.fontSmall
                                                        color: Theme.colorTextDim
                                                    }
                                                    Label {
                                                        visible: kanban.cardWarnings[
                                                                     cardDelegate.flatIndex].length > 0
                                                        text: kanban.cardWarnings[
                                                                  cardDelegate.flatIndex]
                                                        font.pixelSize: Theme.fontSmall
                                                        color: Theme.colorError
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

                Item { width: Theme.spaceMd; height: 1 }
            }
        }
    }
}