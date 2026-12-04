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

import click.mmb2.hermarchy 1.0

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

    // t_dbe4f8c9: the launch view. The bridge sets startupInbox on the first
    // load when the Inbox opens at launch; the page shows it once, then acks.
    Connections {
        target: kanban
        function onStartupInboxChanged() {
            if (kanban.startupInbox) {
                root.showInbox()
                kanban.ackStartupInbox()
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
    function openTaskDetail(taskId, board) {
        drill.push(taskDetailComponent, {taskId: taskId, board: board || ""})
        root.boardRefocus()
    }

    // ── t_5bc81ab7 Inbox: the leftmost board tab. While shown, the columns
    // are replaced by the open-work list; a card opens its detail over the
    // Inbox (Esc pops back to it), never switching the board. ──
    property bool inboxShown: false
    property bool inboxSettingsOpen: false
    // t_beb2a1fe: the "…" popup shows the tab chooser (checkboxes) instead of
    // the jump list while this is set.
    property bool tabChooserOpen: false
    property int inboxCursor: 0

    function showInbox() {
        root.inboxShown = true
        root.inboxCursor = Math.max(0, Math.min(root.inboxCursor, kanban.inboxIds.length - 1))
        kanban.refreshInbox()
    }

    // Leaving the Inbox for a board (tab, filter, Alt+1..4, step).
    function showBoard(slug) {
        root.inboxShown = false
        root.inboxSettingsOpen = false
        kanban.selectBoard(slug)
    }

    function moveInbox(delta) {
        var count = kanban.inboxIds.length
        if (count === 0)
            return
        root.inboxCursor = Math.max(0, Math.min(count - 1, root.inboxCursor + delta))
        inboxList.positionViewAtIndex(root.inboxCursor, ListView.Contain)
    }

    function openInboxCard(index) {
        if (index < 0 || index >= kanban.inboxIds.length)
            return
        root.inboxCursor = index
        root.openTaskDetail(kanban.inboxIds[index], kanban.inboxBoardSlugs[index])
    }

    // Smoke seam (t_de2f93d2): run the row's pointer handler for an index.
    // false while the delegate is not built yet (the caller retries).
    function inboxDebug() {
        return "count=" + inboxList.count + " h=" + inboxList.height + " w=" + inboxList.width
            + " vis=" + inboxList.visible + " shown=" + root.inboxShown
            + " kids=" + inboxList.contentItem.children.length
    }

    function clickInboxRow(index) {
        var row = inboxList.itemAtIndex(index)
        if (row === null)
            return false
        row.pick()
        return true
    }

    // t_d9c20e3c: the read-only worker view. "W" opens the open detail's
    // worker session, or, from the board, opens the highlighted card and
    // starts the view once its detail (and its run) has loaded.
    property bool pendingWorkerOpen: false

    function openWorker() {
        if (kanban.detailOpen) {
            if (kanban.detailWorkerSession.length > 0)
                root.startWorker(kanban.detailWorkerSession)
            return
        }
        if (kanban.selectedFlat < 0)
            return
        root.pendingWorkerOpen = true
        root.openSelected()
    }

    function startWorker(sessionId) {
        root.pendingWorkerOpen = false
        if (workerView.watching && workerView.sessionId == sessionId)
            return
        workerView.open(sessionId)
    }

    function closeWorker() {
        root.pendingWorkerOpen = false
        workerView.close()
    }

    Connections {
        target: kanban
        function onKanbanChanged() {
            if (!root.pendingWorkerOpen || !kanban.detailOpen || kanban.detailBusy)
                return
            if (kanban.detailWorkerSession.length > 0)
                root.startWorker(kanban.detailWorkerSession)
            else
                root.pendingWorkerOpen = false
        }
    }

    // t_4379e8a5: the maximized live worker log (in-app; the card title stays).
    // `logOpen` mirrors the shell's KanbanLog scope flag, set on open and close.
    property bool logOpen: false

    function openLog() {
        if (!kanban.detailOpen || root.logOpen)
            return
        root.logOpen = true
        shell.setLogOpen(true)
        kanban.openTaskLog()
    }

    function closeLog() {
        root.logOpen = false
        shell.setLogOpen(false)
        kanban.closeTaskLog()
        root.boardRefocus()
    }

    function popDetail() {
        root.closeLog()
        root.closeWorker()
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

    // ── Q3 keyboard: the registry's kanban actions reach this page as ONE
    // command string (shell.kanbanCommandRequested). The page only runs it:
    // board commands while the board is the top of the stack, detail
    // commands (KanbanTaskDetail.command) while a task is open. ──
    Connections {
        target: shell
        function onKanbanCommandRequested(command) { root.command(command) }
    }

    function command(name) {
        // t_5bc81ab7: the Inbox tab (the screenshot's --inbox and the tab key path).
        if (name === "kanban.inbox_show") {
            root.showInbox()
            return
        }
        // t_beb2a1fe: the screenshot's --inbox-boards and --tab-chooser.
        if (name === "kanban.inbox_boards") {
            root.showInbox()
            root.inboxSettingsOpen = true
            return
        }
        if (name === "kanban.tab_chooser") {
            root.openFilter()
            root.tabChooserOpen = true
            return
        }
        // t_4379e8a5: the log keys first; while the log is maximized the other
        // kanban keys wait (Esc is the log's, listed before the detail's).
        if (name === "kanban.log_open") {
            root.openLog()
            return
        }
        if (name === "kanban.log_close") {
            root.closeLog()
            return
        }
        if (root.logOpen)
            return
        // t_d9c20e3c: the worker view keys work from the board and the detail.
        if (name === "kanban.worker_open") {
            root.openWorker()
            return
        }
        // t_83fc458a: board tabs and the filter live on the board only.
        if (name.indexOf("kanban.board_") === 0) {
            if (drill.depth <= 1) {
                // Alt+1..4 and the filter's commit leave the Inbox for a board.
                if (name.indexOf("kanban.board_tab_") === 0
                        || name === "kanban.board_filter_commit")
                    root.inboxShown = false
                root.boardCommand(name)
            }
            return
        }
        // t_5bc81ab7: on the Inbox page (no detail open) the cursor keys and
        // Enter act on the Inbox list; other keys fall through.
        if (root.inboxShown && drill.depth <= 1) {
            if (name === "kanban.move_up") { root.moveInbox(-1); return }
            if (name === "kanban.move_down") { root.moveInbox(1); return }
            if (name === "kanban.first") { root.inboxCursor = 0; root.moveInbox(0); return }
            if (name === "kanban.last") { root.moveInbox(kanban.inboxIds.length); return }
            if (name === "kanban.open") { root.openInboxCard(root.inboxCursor); return }
        }
        // drill.depth counts the board itself: 1 = board, 2 = detail open.
        if (drill.depth > 1) {
            if (name === "kanban.close")
                root.closeDetailKey()
            else if (name === "kanban.refresh")
                kanban.refresh()
            else if (drill.currentItem)
                drill.currentItem.command(name)
            return
        }
        switch (name) {
        case "kanban.move_left": kanban.moveSelection(-1, 0); break
        case "kanban.move_right": kanban.moveSelection(1, 0); break
        case "kanban.move_up": kanban.moveSelection(0, -1); break
        case "kanban.move_down": kanban.moveSelection(0, 1); break
        case "kanban.first": kanban.selectEdge(false); break
        case "kanban.last": kanban.selectEdge(true); break
        case "kanban.open": root.openSelected(); break
        case "kanban.refresh": kanban.refresh(); break
        case "kanban.tab_prev": root.stepBoard(-1); break
        case "kanban.tab_next": root.stepBoard(1); break
        case "kanban.toggle_column": root.toggleSelectedColumn(); break
        default: break
        }
    }

    function openSelected() {
        if (kanban.selectedFlat < 0)
            return
        root.openTaskDetail(kanban.cardIds[kanban.selectedFlat])
    }

    // Esc in the detail: a open confirm/summary scrim closes first; the
    // next Esc pops back to the board.
    function closeDetailKey() {
        if (drill.depth <= 1)
            return
        // t_d9c20e3c: Esc closes the worker view first, then the detail.
        if (workerView.watching) {
            root.closeWorker()
            return
        }
        if (drill.currentItem && drill.currentItem.dismissOverlay())
            return
        root.popDetail()
    }

    // t_83fc458a: the board tab and filter commands (Alt+1..4, Alt+F, and
    // Enter / Esc while the filter is open).
    function boardCommand(name) {
        switch (name) {
        case "kanban.board_tab_1": kanban.selectBoardTab(1); break
        case "kanban.board_tab_2": kanban.selectBoardTab(2); break
        case "kanban.board_tab_3": kanban.selectBoardTab(3); break
        case "kanban.board_tab_4": kanban.selectBoardTab(4); break
        case "kanban.board_filter": root.openFilter(); break
        case "kanban.board_filter_commit":
            if (!root.tabChooserOpen) {
                kanban.boardFilterCommit()
                root.syncFilter()
            }
            break
        case "kanban.board_filter_cancel": root.closeFilter(); break
        default: break
        }
    }

    // The filter opens empty with the field focused (Alt+F and the "…" tab).
    function openFilter() {
        if (!kanban.boardFilterOpen) {
            kanban.openBoardFilter()
            boardFilterInput.clear()
            root.tabChooserOpen = false
        }
        root.syncFilter()
        if (root.tabChooserOpen)
            tabChooserBack.forceActiveFocus()
        else
            boardFilterInput.forceActiveFocus()
    }

    // How many boards the tab row shows now (the chooser keeps one).
    function shownTabCount() {
        var n = 0
        for (var i = 0; i < kanban.tabChooserShown.length; i++) {
            if (kanban.tabChooserShown[i] === "true")
                n++
        }
        return n
    }

    function closeFilter() {
        root.tabChooserOpen = false
        kanban.closeBoardFilter()
        root.syncFilter()
        root.boardRefocus()
    }

    // The shell's Enter / Esc are live only while the filter is open.
    function syncFilter() {
        shell.setBoardFilterOpen(kanban.boardFilterOpen)
    }

    // [ and ]: the neighbouring board tab (wraps around).
    function stepBoard(delta) {
        var ids = kanban.boardIds
        if (ids.length === 0)
            return
        var current = 0
        for (var i = 0; i < ids.length; ++i) {
            if (kanban.boardSelected[i] === "true")
                current = i
        }
        var next = (current + delta + ids.length) % ids.length
        root.showBoard(ids[next])
    }

    // c: collapse or expand the column the cursor is on.
    function toggleSelectedColumn() {
        if (kanban.selectedCol < 0)
            return
        kanban.toggleCollapse(kanban.colNames[kanban.selectedCol])
    }

    // Bring an item inside a flickable's viewport (keyboard cursor reveal).
    function revealInFlick(flick, item) {
        var p = item.mapToItem(flick.contentItem, 0, 0)
        if (p.x < flick.contentX)
            flick.contentX = p.x
        else if (p.x + item.width > flick.contentX + flick.width)
            flick.contentX = p.x + item.width - flick.width
        if (p.y < flick.contentY)
            flick.contentY = p.y
        else if (p.y + item.height > flick.contentY + flick.height)
            flick.contentY = p.y + item.height - flick.height
    }

    // Surfaces are NOT drag-scrollable (a drag only selects text); the
    // wheel scrolls them (KanbanWheelScroll.qml).
    // ── column geometry (card Q3): open columns grow to fill the viewport
    // (never narrower than columnMinWidth); the rest scrolls horizontally.
    readonly property int columnMinWidth: 260
    readonly property int railWidth: 56
    readonly property int collapsedCount: {
        var count = 0
        for (var i = 0; i < kanban.colCollapsed.length; ++i) {
            if (kanban.colCollapsed[i] === "true")
                count += 1
        }
        return count
    }
    readonly property real columnWidth: {
        var n = kanban.colNames.length
        if (n === 0)
            return columnMinWidth
        var open = Math.max(1, n - collapsedCount)
        var avail = columnsFlickable.width - 2 * Theme.spaceSm
                    - (n - 1) * Theme.spaceMd - collapsedCount * railWidth
        return Math.max(columnMinWidth, Math.floor(avail / open))
    }

    Component {
        id: taskDetailComponent
        KanbanTaskDetail {
            onOpenWorkerRequested: root.openWorker()
            onOpenLogRequested: root.openLog()
        }
    }

    WorkerView {
        id: workerView
    }

    // The smoke driver reads the worker view through the page.
    readonly property var worker: workerView

    // t_4379e8a5: the maximized live log sits over the stack while it is open.
    KanbanLogView {
        id: logView
        z: 25
        anchors.fill: parent
        onBackRequested: root.closeLog()
    }

    // The smoke driver reads the maximized log through the page.
    readonly property var log: logView

    // The read-only live view sits over the stack while a worker is watched.
    WorkerWatch {
        id: workerPanel
        z: 20
        anchors.fill: parent
        worker: workerView
        onCloseRequested: root.closeWorker()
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
        ignoreUnknownSignals: true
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
    component TabAction: HToolButton {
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
            HToolButton {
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
                     && kanban.error.length === 0 && !root.inboxShown
            subtitle: qsTr("Loading kanban board…")
        }

        EmptyState {
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: !kanban.loading && kanban.selectedBoardId.length === 0
                     && kanban.error.length === 0 && !root.inboxShown
            title: qsTr("No boards found.")
            subtitle: qsTr("Hermes kanban boards will appear here.")
        }

        // ── boards switcher (mobile tab row, displayName per tab) ──
        // t_83fc458a: fewer than five visible boards show every tab; from five
        // on, the first four plus a "…" tab. t_beb2a1fe: the "…" tab is always
        // there when a board exists; it opens the jump filter (Alt+F) and the
        // tab chooser that shows or hides tabs.
        Row {
            id: boardTabs
            visible: kanban.boardTabLabels.length > 0
            Layout.fillWidth: true
            Layout.leftMargin: Theme.spaceSm
            Layout.rightMargin: Theme.spaceSm
            spacing: Theme.spaceXs

            TabAction {
                id: inboxTab
                activeFocusOnTab: false

                contentItem: Text {
                    text: qsTr("Inbox")
                    color: root.inboxShown ? Theme.colorText : Theme.colorTextDim
                    font.pixelSize: Theme.fontSmall
                    font.bold: root.inboxShown
                    horizontalAlignment: Text.AlignHCenter
                    verticalAlignment: Text.AlignVCenter
                }

                onClicked: root.showInbox()
            }

            Repeater {
                model: kanban.boardTabLabels.length

                delegate: TabAction {
                    id: boardTab
                    required property int index

                    // The parallel array's selected flag ("true"/"false").
                    readonly property bool active: !root.inboxShown
                                                   && kanban.boardTabSelected[boardTab.index]
                                                   === "true"

                    contentItem: Text {
                        text: kanban.boardTabLabels[boardTab.index]
                        color: boardTab.active ? Theme.colorText : Theme.colorTextDim
                        font.pixelSize: Theme.fontSmall
                        font.bold: boardTab.active
                        horizontalAlignment: Text.AlignHCenter
                        verticalAlignment: Text.AlignVCenter
                    }

                    onClicked: root.showBoard(kanban.boardTabIds[boardTab.index])
                }
            }

            TabAction {
                id: boardOverflowTab
                visible: kanban.boardChooser
                activeFocusOnTab: false

                contentItem: Text {
                    text: "…"
                    color: kanban.boardFilterOpen ? Theme.colorText : Theme.colorTextDim
                    font.pixelSize: Theme.fontSmall
                    font.bold: kanban.boardFilterOpen
                    horizontalAlignment: Text.AlignHCenter
                    verticalAlignment: Text.AlignVCenter
                }

                onClicked: root.openFilter()
            }
        }

        // ── t_83fc458a board filter: opened by Alt+F or the "…" tab. Typing
        // narrows the jump list; Enter opens the top match; Esc closes. Printable
        // keys go to the field; Enter, Esc and Alt combos go to the registry.
        // t_beb2a1fe: "Choose tab boards…" swaps the list for checkboxes over
        // every board (hidden ones included), so a hidden tab can come back. ──
        Rectangle {
            id: boardFilterPanel
            visible: kanban.boardFilterOpen
            Layout.fillWidth: true
            Layout.leftMargin: Theme.spaceSm
            Layout.rightMargin: Theme.spaceSm
            implicitHeight: filterColumn.implicitHeight + 2 * Theme.spaceXs
            color: Theme.colorSurface
            border.width: 1
            border.color: Theme.colorBorder

            ColumnLayout {
                id: filterColumn
                anchors.fill: parent
                anchors.margins: Theme.spaceXs
                spacing: Theme.spaceXs

                HTextField {
                    id: boardFilterInput
                    Layout.fillWidth: true
                    visible: !root.tabChooserOpen
                    activeFocusOnTab: true
                    placeholderText: qsTr("Filter boards")
                    onTextChanged: kanban.setBoardFilterQuery(text)

                    Keys.onPressed: (event) => {
                        var registry = event.key === Qt.Key_Return
                                       || event.key === Qt.Key_Enter
                                       || event.key === Qt.Key_Escape
                                       || (event.modifiers & Qt.AltModifier)
                        if (registry && shell.handleKey(event.key, event.modifiers, event.text))
                            event.accepted = true
                    }
                }

                // The jump list: visible tab boards only.
                Repeater {
                    model: root.tabChooserOpen ? 0 : kanban.boardFilterLabels.length

                    delegate: TabAction {
                        id: filterRow
                        required property int index
                        Layout.fillWidth: true
                        readonly property bool active: kanban.boardFilterSelected[filterRow.index]
                                                       === "true"

                        contentItem: Text {
                            text: kanban.boardFilterLabels[filterRow.index]
                            color: filterRow.active ? Theme.colorText : Theme.colorTextDim
                            font.pixelSize: Theme.fontSmall
                            font.bold: filterRow.active
                            elide: Text.ElideRight
                            verticalAlignment: Text.AlignVCenter
                        }

                        onClicked: {
                            root.showBoard(kanban.boardFilterIds[filterRow.index])
                            root.closeFilter()
                        }
                    }
                }

                Label {
                    visible: !root.tabChooserOpen && kanban.boardFilterLabels.length === 0
                    Layout.fillWidth: true
                    text: qsTr("No boards match.")
                    color: Theme.colorTextDim
                    font.pixelSize: Theme.fontSmall
                }

                // ── t_beb2a1fe tab chooser: one checkbox per board. Ticked =
                // shown on the tab row. The last shown board stays locked. The
                // Inbox has its own list (Inbox boards…). ──
                Label {
                    visible: root.tabChooserOpen
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    text: qsTr("Tab boards: tick the boards to show on the tab row. Hiding a tab does not change the Inbox.")
                    color: Theme.colorTextDim
                    font.pixelSize: Theme.fontSmall
                }

                Repeater {
                    model: root.tabChooserOpen ? kanban.tabChooserLabels.length : 0

                    delegate: HCheckBox {
                        id: tabChoice
                        required property int index
                        readonly property bool shown: kanban.tabChooserShown[tabChoice.index] === "true"

                        Layout.fillWidth: true
                        text: kanban.tabChooserLabels[tabChoice.index]
                        checked: shown
                        enabled: !(shown && root.shownTabCount() <= 1)
                        onToggled: {
                            kanban.setTabBoardShown(kanban.tabChooserIds[tabChoice.index], checked)
                            checked = Qt.binding(() => tabChoice.shown)
                        }
                        background: Rectangle {
                            color: tabChoice.hovered ? Theme.colorSurfaceHover : Theme.colorSurface
                        }
                    }
                }

                HToolButton {
                    id: tabChooserBack
                    Layout.alignment: Qt.AlignRight
                    text: root.tabChooserOpen ? qsTr("Back to jump list") : qsTr("Choose tab boards…")
                    activeFocusOnTab: true
                    onClicked: {
                        root.tabChooserOpen = !root.tabChooserOpen
                        if (!root.tabChooserOpen)
                            boardFilterInput.forceActiveFocus()
                    }
                }
            }
        }

        Label {
            visible: kanban.selectedBoardId.length > 0
                     && kanban.colNames.length === 0 && !root.inboxShown
            Layout.fillWidth: true
            horizontalAlignment: Text.AlignHCenter
            text: qsTr("No columns found for this board.")
            color: Theme.colorTextDim
        }

        // ── t_5bc81ab7 Inbox header: the open-work count and the settings
        // toggle (the board list that limits the Inbox) ──
        RowLayout {
            visible: root.inboxShown
            Layout.fillWidth: true
            Layout.leftMargin: Theme.spaceSm
            Layout.rightMargin: Theme.spaceSm
            spacing: Theme.spaceSm

            Label {
                Layout.fillWidth: true
                text: qsTr("%1 open across %2 boards").arg(kanban.inboxIds.length).arg(kanban.inboxSettingsSlugs.length)
                color: Theme.colorTextDim
                font.pixelSize: Theme.fontSmall
                elide: Text.ElideRight
            }
            HToolButton {
                text: root.inboxSettingsOpen ? qsTr("Close inbox boards") : qsTr("Inbox boards…")
                activeFocusOnTab: true
                onClicked: root.inboxSettingsOpen = !root.inboxSettingsOpen
            }
        }

        // The Inbox settings list (t_beb2a1fe): untick a board to hide its work
        // from the Inbox. It does not touch the tab row. All ticked reads every
        // board (the default); none ticked shows the "Nothing open" state.
        Rectangle {
            id: inboxSettingsPanel
            visible: root.inboxShown && root.inboxSettingsOpen
            Layout.fillWidth: true
            Layout.leftMargin: Theme.spaceSm
            Layout.rightMargin: Theme.spaceSm
            implicitHeight: settingsColumn.implicitHeight + 2 * Theme.spaceXs
            color: Theme.colorSurface
            border.width: 1
            border.color: Theme.colorBorder

            ColumnLayout {
                id: settingsColumn
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.top: parent.top
                anchors.margins: Theme.spaceXs
                spacing: 0

                Label {
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    text: qsTr("Inbox boards: the Inbox reads the ticked boards. Tab visibility is a separate setting.")
                    color: Theme.colorTextDim
                    font.pixelSize: Theme.fontSmall
                }

                Repeater {
                    model: kanban.inboxSettingsSlugs.length

                    delegate: HCheckBox {
                        id: settingRow
                        required property int index
                        readonly property bool picked: kanban.inboxSettingsPicked[settingRow.index] === "true"

                        Layout.fillWidth: true
                        text: kanban.inboxSettingsLabels[settingRow.index]
                        checked: picked
                        onToggled: {
                            kanban.setInboxBoard(kanban.inboxSettingsSlugs[settingRow.index], checked)
                            checked = Qt.binding(() => settingRow.picked)
                        }
                        background: Rectangle {
                            color: settingRow.hovered ? Theme.colorSurfaceHover : Theme.colorSurface
                        }
                    }
                }
            }
        }

        Label {
            visible: root.inboxShown && kanban.inboxError.length > 0
            Layout.fillWidth: true
            Layout.leftMargin: Theme.spaceSm
            Layout.rightMargin: Theme.spaceSm
            wrapMode: Text.WordWrap
            text: kanban.inboxError
            color: Theme.colorTextDim
            font.pixelSize: Theme.fontSmall
        }

        // The Inbox list: one block per open card, grouped by status section
        // (t_e7def01a). The section header rides the first card of its section.
        ListView {
            id: inboxList
            visible: root.inboxShown
            Layout.fillWidth: true
            Layout.fillHeight: true
            Layout.leftMargin: Theme.spaceSm
            Layout.rightMargin: Theme.spaceSm
            clip: true
            spacing: Theme.spaceXs
            model: kanban.inboxIds.length
            interactive: false

            KanbanWheelScroll { flick: inboxList }

            delegate: ColumnLayout {
                id: inboxRow
                required property int index

                width: inboxList.width
                spacing: 0

                Label {
                    id: sectionLabel
                    visible: text.length > 0
                    Layout.fillWidth: true
                    Layout.topMargin: Theme.spaceXs
                    Layout.bottomMargin: Theme.spaceXs
                    text: kanban.inboxSectionHeaders[inboxRow.index]
                    color: Theme.colorTextDim
                    font.pixelSize: Theme.fontSmall
                    font.bold: true
                    elide: Text.ElideRight
                }

                // The row's pointer handler; `pick()` lets the smoke run the
                // same handler the pointer does (t_de2f93d2).
                function pick() { rowPointer.clicked(null) }

                // One flat card: square corners, 1 px outer border, no inner
                // dividers. Four lines: title; id, board, status, assignee,
                // priority; links and age; (no comment snippet: the list
                // endpoint does not carry one).
                Rectangle {
                    id: inboxCard
                    Layout.fillWidth: true
                    implicitHeight: cardLines.implicitHeight + 2 * Theme.spaceSm
                    color: Theme.colorSurface
                    border.width: 1
                    border.color: inboxRow.index === root.inboxCursor ? Theme.colorAccent : Theme.colorBorder

                    ColumnLayout {
                        id: cardLines
                        anchors.left: parent.left
                        anchors.right: parent.right
                        anchors.top: parent.top
                        anchors.margins: Theme.spaceSm
                        spacing: Theme.spaceXs

                        // Line 1: the title.
                        Label {
                            Layout.fillWidth: true
                            text: kanban.inboxTitles[inboxRow.index]
                            color: Theme.colorText
                            font.pixelSize: Theme.fontDefault
                            elide: Text.ElideRight
                        }

                        // Line 2: id, board, status pill, assignee, priority.
                        RowLayout {
                            id: metaLine
                            Layout.fillWidth: true
                            spacing: Theme.spaceSm

                            Label {
                                text: kanban.inboxShortIds[inboxRow.index]
                                color: Theme.colorTextDim
                                font.family: Theme.fontMonoFamily
                                font.pixelSize: Theme.fontSmall
                            }
                            Rectangle {
                                id: statusPill
                                implicitWidth: pillText.implicitWidth + 2 * Theme.spaceXs
                                implicitHeight: pillText.implicitHeight + Theme.spaceXs
                                color: Theme.colorSurfaceAlt
                                border.width: 1
                                border.color: pillTone
                                readonly property color pillTone: kanban.inboxStatusSlots[inboxRow.index] === "success" ? Theme.colorSuccess
                                    : kanban.inboxStatusSlots[inboxRow.index] === "info" ? Theme.colorInfo
                                    : kanban.inboxStatusSlots[inboxRow.index] === "error" ? Theme.colorError
                                    : kanban.inboxStatusSlots[inboxRow.index] === "warning" ? Theme.colorWarning
                                    : Theme.colorNeutral
                                Label {
                                    id: pillText
                                    anchors.centerIn: parent
                                    text: kanban.inboxStatuses[inboxRow.index]
                                    color: Theme.colorText
                                    font.pixelSize: Theme.fontSmall
                                }
                            }
                            Label {
                                Layout.fillWidth: true
                                text: kanban.inboxBoardLabels[inboxRow.index]
                                color: Theme.colorTextDim
                                font.pixelSize: Theme.fontSmall
                                elide: Text.ElideRight
                            }
                            Label {
                                visible: text.length > 0
                                text: kanban.inboxAssignees[inboxRow.index]
                                color: Theme.colorTextDim
                                font.pixelSize: Theme.fontSmall
                                elide: Text.ElideRight
                            }
                            Label {
                                visible: text.length > 0
                                text: kanban.inboxPriorities[inboxRow.index].length > 0
                                    ? "p" + kanban.inboxPriorities[inboxRow.index] : ""
                                color: Theme.colorWarning
                                font.pixelSize: Theme.fontSmall
                            }
                        }

                        // Line 3: parent / child counts and the age.
                        Label {
                            Layout.fillWidth: true
                            visible: text.length > 0
                            text: [kanban.inboxLinks[inboxRow.index], kanban.inboxTimes[inboxRow.index]]
                                .filter(function (part) { return part.length > 0 })
                                .join("  ·  ")
                            color: Theme.colorTextDim
                            font.pixelSize: Theme.fontSmall
                            elide: Text.ElideRight
                        }
                    }

                    MouseArea {
                        id: rowPointer
                        anchors.fill: parent
                        onClicked: {
                            root.inboxCursor = inboxRow.index
                            root.openInboxCard(inboxRow.index)
                        }
                    }
                }
            }
        }

        Label {
            visible: root.inboxShown && kanban.inboxIds.length === 0 && !kanban.loading
                     && kanban.inboxError.length === 0
            Layout.fillWidth: true
            horizontalAlignment: Text.AlignHCenter
            text: qsTr("Nothing open across the boards.")
            color: Theme.colorTextDim
        }

        // ── the columns (mobile LazyRow wire order) + their cards ──
        // The engine flattens the VISIBLE cards (collapse applied) and
        // carries each column's start offset within that flat list, so a
        // collapsed middle column hides only its own cards.
        Flickable {
            id: columnsFlickable
            visible: kanban.selectedBoardId.length > 0
                     && kanban.colNames.length > 0 && !root.inboxShown
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            contentWidth: columnsRow.width
            contentHeight: height
            interactive: false

            KanbanWheelScroll { flick: columnsFlickable }

            // Keyboard cursor on a column without a visible card (the
            // collapsed rail or an empty column): the column ring.
            Rectangle {
                id: columnRing
                readonly property Item target: kanban.selectedCol >= 0
                                               ? colRepeater.itemAt(kanban.selectedCol)
                                               : null
                visible: target !== null && kanban.selectedFlat < 0
                x: target ? target.x + columnsRow.x : 0
                y: target ? target.y + columnsRow.y : 0
                width: target ? target.width : 0
                height: target ? target.height : 0
                z: 1
                color: "transparent"
                radius: Theme.radiusSm
                border.width: 1
                border.color: Theme.colorAccent
            }

            Row {
                id: columnsRow
                x: Theme.spaceSm
                y: Theme.spaceXs
                spacing: Theme.spaceMd

                Repeater {
                    id: colRepeater
                    model: kanban.colNames.length

                    delegate: ColumnLayout {
                        id: colDelegate
                        required property int index

                        readonly property int colIndex: colDelegate.index
                        readonly property bool collapsed:
                            kanban.colCollapsed[colDelegate.colIndex] === "true"

                        width: colDelegate.collapsed ? root.railWidth : root.columnWidth
                        height: columnsFlickable.height - 2 * Theme.spaceXs
                        spacing: Theme.spaceXs

                        // The cursor moved onto this column: reveal it.
                        Connections {
                            target: kanban
                            function onSelectedColChanged() {
                                if (kanban.selectedCol === colDelegate.colIndex)
                                    root.revealInFlick(columnsFlickable, colDelegate)
                            }
                        }

                        // ── collapsed rail (status dot + count + 3-letter
                        // label + expand affordance, mobile rail shape) ──
                        Rectangle {
                            visible: colDelegate.collapsed
                            Layout.preferredWidth: root.railWidth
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
                                HToolButton {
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
                                HToolButton {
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
                                id: colCardsFlick
                                Layout.fillWidth: true
                                Layout.fillHeight: true
                                clip: true
                                contentWidth: width
                                contentHeight: colCards.height
                                interactive: false

                                KanbanWheelScroll { flick: colCardsFlick }

                                Column {
                                    id: colCards
                                    // The COLUMN's width (card Q3 bug fix):
                                    // the whole board viewport cut the cards
                                    // off on the right.
                                    width: colCardsFlick.width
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

                                            // The keyboard cursor sits on this card.
                                            readonly property bool selected:
                                                kanban.selectedFlat === cardDelegate.flatIndex

                                            // Reveal the cursor's card (and its column).
                                            Connections {
                                                target: kanban
                                                function onSelectedFlatChanged() {
                                                    if (cardDelegate.selected) {
                                                        root.revealInFlick(columnsFlickable, colDelegate)
                                                        root.revealInFlick(colCardsFlick, cardDelegate)
                                                    }
                                                }
                                            }

                                            width: parent.width
                                            height: cardCol.implicitHeight
                                                    + 2 * Theme.spaceSm
                                            radius: Theme.radiusSm
                                            color: Theme.colorSurface
                                            border.width: 1
                                            border.color: cardDelegate.selected
                                                          ? Theme.colorAccent : Theme.colorBorder

                                            // The card affordance: a click
                                            // selects the card and opens its
                                            // drill-in detail (mobile tap parity).
                                            MouseArea {
                                                anchors.fill: parent
                                                cursorShape: Qt.PointingHandCursor
                                                onClicked: {
                                                    kanban.selectCard(cardDelegate.flatIndex)
                                                    root.openTaskDetail(
                                                        kanban.cardIds[
                                                            cardDelegate.flatIndex])
                                                }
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
                                                    wrapMode: Text.Wrap
                                                    maximumLineCount: 2
                                                    font.pixelSize: Theme.fontDefault
                                                    font.bold: true
                                                    color: Theme.colorText
                                                }

                                                // ── summary (latest ?: body) ──
                                                Label {
                                                    Layout.fillWidth: true
                                                    visible: (kanban.cardSummaries[cardDelegate.flatIndex] || "").length > 0
                                                    text: (kanban.cardSummaries[cardDelegate.flatIndex] || "")
                                                    elide: Text.ElideRight
                                                    wrapMode: Text.Wrap
                                                    maximumLineCount: 3
                                                    font.pixelSize: Theme.fontSmall
                                                    color: Theme.colorTextDim
                                                }

                                                // ── footer: assignee + counts ──
                                                RowLayout {
                                                    Layout.fillWidth: true
                                                    spacing: Theme.spaceXs

                                                    Label {
                                                        visible: (kanban.cardAssignees[cardDelegate.flatIndex] || "").length > 0
                                                        text: (kanban.cardAssignees[cardDelegate.flatIndex] || "")
                                                        elide: Text.ElideRight
                                                        font.pixelSize: Theme.fontSmall
                                                        color: Theme.colorTextDim
                                                    }
                                                    Item {
                                                        Layout.fillWidth: true
                                                        height: 1
                                                    }
                                                    Label {
                                                        visible: (kanban.cardPriorities[cardDelegate.flatIndex] || "").length > 0
                                                        text: (kanban.cardPriorities[cardDelegate.flatIndex] || "")
                                                        font.pixelSize: Theme.fontSmall
                                                        color: Theme.colorWarning
                                                    }
                                                    Label {
                                                        visible: (kanban.cardProgresses[cardDelegate.flatIndex] || "").length > 0
                                                        text: (kanban.cardProgresses[cardDelegate.flatIndex] || "")
                                                        font.pixelSize: Theme.fontSmall
                                                        color: Theme.colorTextDim
                                                    }
                                                    Label {
                                                        visible: (kanban.cardComments[cardDelegate.flatIndex] || "").length > 0
                                                        text: (kanban.cardComments[cardDelegate.flatIndex] || "")
                                                        font.pixelSize: Theme.fontSmall
                                                        color: Theme.colorTextDim
                                                    }
                                                    Label {
                                                        visible: (kanban.cardLinks[cardDelegate.flatIndex] || "").length > 0
                                                        text: (kanban.cardLinks[cardDelegate.flatIndex] || "")
                                                        font.pixelSize: Theme.fontSmall
                                                        color: Theme.colorTextDim
                                                    }
                                                    Label {
                                                        visible: (kanban.cardWarnings[cardDelegate.flatIndex] || "").length > 0
                                                        text: (kanban.cardWarnings[cardDelegate.flatIndex] || "")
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