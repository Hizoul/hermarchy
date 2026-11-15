// Card E2.5 kanban task detail: the drill-in page pushed INSIDE the kanban
// surface's own StackView (NOT a SCREENS-table entry; Esc / Back pops to the
// board — the pop lives in KanbanScreen via backRequested). Data + truth are
// the bridge's detail_* properties (typed REST get_task — engine-own); this
// file only binds vectors and forwards commands. The needs_input flow is
// first-class: the block question leads, the answer rides a COMMENT
// (submitComment), and the unblock PATCH ({"status": "ready"}) follows in one
// user action (applyAnswer). Confirm/summary gates mirror mobile's dialog
// rules (Complete demands a non-blank summary; Block/Archive confirm).
// Colors come exclusively from the Theme singleton tokens.
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

import click.mmb2.hermarchy 1.0

Item {
    id: root

    // The pushed task id (set via StackView push(component, properties) —
    // a REQUIRED property is silently rejected there and destroys the
    // item on this Qt; a plain property writes fine before
    // Component.onCompleted).
    property string taskId: ""
    // t_5bc81ab7: the board the Inbox read the task from ("" = the selected
    // board). Set only by an Inbox open; the detail is then read-only.
    property string board: ""
    signal backRequested()

    // The detail page is OPAQUE (the board stays in the stack beneath it).
    Rectangle {
        anchors.fill: parent
        color: Theme.colorBackground
    }

    focus: true

    // The page opens its own task the moment it is pushed (the taskId lands
    // with the push properties) — the drill-in's ONE opener, so a stale
    // openTask from the card can never double-fire.
    Component.onCompleted: root.board.length > 0
                           ? kanban.openInboxTask(root.taskId, root.board)
                           : kanban.openTask(root.taskId)

    // The confirm-scrim's pending action (local presentational state; the
    // engine re-gates the same matrix).
    property string confirmAction: ""
    // The read-only worker view button (KanbanScreen opens it).
    signal openWorkerRequested()
    // t_4379e8a5: the maximized live worker log (the page opens it).
    signal openLogRequested()

    // The summary dialog is a Complete-only gate.
    property bool summaryOpen: false

    // The shell's ConfirmDialog scope (Enter / Esc / Backspace) is live only
    // while this page reports an open confirm.
    onConfirmActionChanged: shell.setConfirmOpen(root.confirmAction.length > 0)
    Component.onDestruction: shell.setConfirmOpen(false)

    // Mobile confirmRes copy (KanbanScreen.kt labelRes/confirmRes port).
    function confirmMessage(actionLabel) {
        if (actionLabel === "Block")
            return qsTr("Mark this task as blocked? The worker's claim is released.")
        if (actionLabel === "Archive")
            return qsTr("Archive this task? It disappears from the default board view.")
        return qsTr("Complete this task? The worker's claim is released.")
    }

    // The action button's handler (the smoke drives this same seam; the
    // engine re-gates the same matrix). needsSummary → the Complete
    // summary dialog; needsConfirm → the confirm scrim; direct actions
    // fire immediately.
    function pressAction(actionLabel) {
        for (var i = 0; i < kanban.detailActionLabels.length; ++i) {
            if (kanban.detailActionLabels[i] !== actionLabel)
                continue
            if (kanban.detailActionNeedsSummary[i] === "true") {
                root.summaryOpen = true
                return
            }
            if (kanban.detailActionNeedsConfirm[i] === "true") {
                root.confirmAction = actionLabel
                return
            }
            kanban.applyAction(actionLabel, "")
            return
        }
    }

    // Whether the needs-input answer composer is on screen.
    readonly property bool answerOpen: kanban.detailStatus === "blocked"
                                       && kanban.detailQuestion.length > 0

    // ── Q3 keyboard: the detail's commands (KanbanScreen forwards here
    // while a task is open). Mnemonics: u unblock, b block, d complete,
    // x archive, t triage, p ready, a answer, Ctrl+Enter submit. Esc is
    // the registry's kanban.close (KanbanScreen pops the page). ──
    function command(name) {
        switch (name) {
        case "kanban.focus_answer": root.focusAnswer(); break
        case "kanban.submit": root.submitFocused(); break
        case "kanban.triage": root.pressAction("Triage"); break
        case "kanban.ready": root.pressAction("Ready"); break
        case "kanban.unblock": root.pressAction("Unblock"); break
        case "kanban.block": root.pressAction("Block"); break
        case "kanban.complete": root.pressAction("Complete"); break
        case "kanban.archive": root.pressAction("Archive"); break
        case "kanban.confirm": root.confirmRun(); break
        case "kanban.confirm_cancel": root.confirmAction = ""; break
        default: break
        }
    }

    // Enter (registry kanban.confirm): run the gated action, same as the
    // confirm button. Only meaningful while the confirm is open.
    function confirmRun() {
        if (root.confirmAction.length === 0)
            return
        kanban.applyAction(root.confirmAction, "")
        root.confirmAction = ""
    }

    // Esc: an open confirm or summary scrim closes first (returns true);
    // with nothing open the caller pops the page.
    function dismissOverlay() {
        if (root.confirmAction.length > 0) {
            root.confirmAction = ""
            return true
        }
        if (root.summaryOpen) {
            summaryArea.clear()
            root.summaryOpen = false
            return true
        }
        return false
    }

    function focusAnswer() {
        if (root.answerOpen)
            answerArea.forceActiveFocus()
    }

    // Ctrl+Enter: post whichever text field holds the focus, when its
    // action is allowed and the text is not blank.
    function submitFocused() {
        if (root.summaryOpen) {
            if (summaryArea.text.trim().length > 0) {
                kanban.applyAction("Complete", summaryArea.text)
                summaryArea.clear()
                root.summaryOpen = false
            }
            return
        }
        if (answerArea.activeFocus) {
            if (root.answerOpen && !kanban.detailBusy
                    && answerArea.text.trim().length > 0) {
                kanban.applyAnswer(answerArea.text)
                answerArea.clear()
            }
            return
        }
        if (commentArea.activeFocus && !kanban.detailBusy
                && commentArea.text.trim().length > 0) {
            kanban.submitComment(commentArea.text)
            commentArea.clear()
        }
    }

    // Read-only text the mouse can select (card Q3). activeFocusOnPress is
    // off so a click selects without taking the keyboard from the board
    // shortcuts.
    component SelectableText: TextEdit {
        readOnly: true
        selectByMouse: true
        activeFocusOnPress: false
        wrapMode: TextEdit.Wrap
        color: Theme.colorText
        selectionColor: Theme.colorAccent
        selectedTextColor: Theme.colorBackground
        font.pixelSize: Theme.fontDefault
        // A TextEdit reports implicitHeight 0 inside a layout (Q2 lesson):
        // size it from its laid-out content for both the layout and the item.
        height: contentHeight
        Layout.preferredHeight: contentHeight
    }

    // A composer whose Ctrl+Enter reaches the registry (kanban.submit)
    // instead of inserting a newline. Plain Enter still types a newline.
    component SubmitTextArea: HTextArea {
        wrapMode: TextEdit.Wrap
        activeFocusOnTab: true
        color: Theme.colorText
        placeholderTextColor: Theme.colorTextDim
        selectByMouse: true
        Keys.onPressed: (event) => {
            if ((event.key === Qt.Key_Return || event.key === Qt.Key_Enter)
                    && (event.modifiers & Qt.ControlModifier)) {
                if (shell.handleKey(event.key, event.modifiers, event.text))
                    event.accepted = true
            }
        }
    }

    // A titled block of the detail page. A plain ColumnLayout, not the themed
    // HGroupBox: the group box does not size itself from layout children
    // (rendered overlapping in the Q3 detail capture). The title is the dim
    // section label the group box carried.
    component DetailSection: ColumnLayout {
        id: section
        property string title: ""
        default property alias content: body.data

        Layout.fillWidth: true
        Layout.leftMargin: Theme.spaceSm
        Layout.rightMargin: Theme.spaceSm
        spacing: Theme.spaceXs

        Label {
            visible: section.title.length > 0
            Layout.fillWidth: true
            text: section.title
            font.pixelSize: Theme.fontSmall
            font.bold: true
            color: Theme.colorTextDim
        }
        ColumnLayout {
            id: body
            Layout.fillWidth: true
            spacing: Theme.spaceXs
        }
    }

    // Hidden helper for the copy-task-id button (TextEdit.copy is the
    // clipboard path QML offers).
    TextEdit {
        id: idCopy
        width: 1
        height: 1
        opacity: 0
    }

    ColumnLayout {
        anchors.fill: parent
        spacing: 0

        // ── header: back, title, short id ──
        RowLayout {
            Layout.fillWidth: true
            Layout.margins: Theme.spaceSm
            spacing: Theme.spaceSm

            HToolButton {
                text: qsTr("←")
                activeFocusOnTab: true
                onClicked: root.backRequested()
            }
            Label {
                Layout.fillWidth: true
                text: kanban.detailTaskId.length > 0 ? kanban.detailTitle
                                                     : qsTr("Task details")
                elide: Text.ElideRight
                font.pixelSize: Theme.fontHeading
                font.bold: true
                color: Theme.colorText
            }
            Label {
                visible: kanban.detailTaskId.length > 0
                text: "#" + kanban.detailTaskId.replace(/^t_/, "").slice(0, 8)
                font.pixelSize: Theme.fontSmall
                color: Theme.colorTextDim
            }
            HToolButton {
                text: qsTr("Copy ID")
                activeFocusOnTab: true
                visible: kanban.detailTaskId.length > 0
                onClicked: {
                    idCopy.text = kanban.detailTaskId
                    idCopy.selectAll()
                    idCopy.copy()
                }
            }
        }

        LoadingState {
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: kanban.detailOpen && kanban.detailBusy
                     && kanban.detailTitle.length === 0
            subtitle: qsTr("Loading task…")
        }

        ErrorState {
            Layout.fillWidth: true
            Layout.fillHeight: true
            showRetry: true
            visible: kanban.detailOpen && kanban.detailError.length > 0
                     && kanban.detailTitle.length === 0
            message: kanban.detailError
            onRetry: kanban.detailReadonly
                     ? kanban.openInboxTask(kanban.detailTaskId, root.board)
                     : kanban.openTask(kanban.detailTaskId)
        }

        HScrollView {
            id: detailScroll
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: kanban.detailTitle.length > 0
            contentWidth: width

            // Not drag-scrollable (card Q3): the wheel scrolls it and the
            // scrollbar drags it; a drag over text selects.
            Component.onCompleted: detailScroll.contentItem.interactive = false

            KanbanWheelScroll { flick: detailScroll.contentItem }

            ColumnLayout {
                id: detailCol
                width: detailCol.parent.width
                spacing: Theme.spaceMd

                // ── LEAD: the blocked task's human question (block_reason
                // composition rides the engine; "" hides) ──
                Rectangle {
                    visible: kanban.detailQuestion.length > 0
                    Layout.fillWidth: true
                    Layout.leftMargin: Theme.spaceSm
                    Layout.rightMargin: Theme.spaceSm
                    Layout.topMargin: Theme.spaceXs
                    implicitHeight: questionCol.implicitHeight + 2 * Theme.spaceSm
                    radius: Theme.radiusSm
                    color: Theme.colorSurface
                    border.width: 1
                    border.color: Theme.colorError

                    ColumnLayout {
                        id: questionCol
                        x: Theme.spaceSm
                        y: Theme.spaceSm
                        width: questionCol.parent.width - 2 * Theme.spaceSm
                        spacing: Theme.spaceXs

                        Label {
                            text: kanban.detailStatus === "blocked"
                                      ? qsTr("Blocked — needs human input")
                                      : qsTr("Blocked question (past)")
                            font.pixelSize: Theme.fontDefault
                            font.bold: true
                            color: Theme.colorError
                        }
                        SelectableText {
                            Layout.fillWidth: true
                            text: kanban.detailQuestion
                        }
                    }
                }

                // ── block chips (typed kind, retained across unblock —
                // rendered CURRENT only while the task sits blocked) ──
                RowLayout {
                    visible: kanban.detailBlockKind.length > 0
                             && kanban.detailStatus === "blocked"
                    Layout.fillWidth: true
                    Layout.leftMargin: Theme.spaceSm
                    Layout.rightMargin: Theme.spaceSm
                    spacing: Theme.spaceXs

                    Label {
                        text: kanban.detailBlockKind
                        font.pixelSize: Theme.fontSmall
                        color: Theme.colorError
                    }
                    Label {
                        visible: kanban.detailRecurrences.length > 0
                        text: qsTr("unblock loop ×%1").arg(kanban.detailRecurrences)
                        font.pixelSize: Theme.fontSmall
                        color: Theme.colorTextDim
                    }
                }

                // ── meta (mobile table): status / assignee / priority /
                // links / last failure ──
                DetailSection {
                    title: qsTr("Details")
                    Layout.fillWidth: true
                    Layout.leftMargin: Theme.spaceSm
                    Layout.rightMargin: Theme.spaceSm
                    GridLayout {
                        width: parent.width
                        height: implicitHeight
                        columns: 2
                        columnSpacing: Theme.spaceMd
                        rowSpacing: Theme.spaceXs

                        Label { text: qsTr("Status"); font.pixelSize: Theme.fontSmall; color: Theme.colorTextDim }
                        SelectableText { Layout.fillWidth: true; text: kanban.detailStatus; font.bold: true }
                        Label { visible: kanban.detailAssignee.length > 0; text: qsTr("Assignee"); font.pixelSize: Theme.fontSmall; color: Theme.colorTextDim }
                        SelectableText { visible: kanban.detailAssignee.length > 0; Layout.fillWidth: true; text: kanban.detailAssignee }
                        Label { visible: kanban.detailPriority.length > 0; text: qsTr("Priority"); font.pixelSize: Theme.fontSmall; color: Theme.colorTextDim }
                        SelectableText { visible: kanban.detailPriority.length > 0; Layout.fillWidth: true; text: kanban.detailPriority; color: Theme.colorWarning }
                        Label { visible: kanban.detailLinks.length > 0; text: qsTr("Links"); font.pixelSize: Theme.fontSmall; color: Theme.colorTextDim }
                        SelectableText { visible: kanban.detailLinks.length > 0; Layout.fillWidth: true; text: kanban.detailLinks }
                        Label { visible: kanban.detailFailure.length > 0; text: qsTr("Last failure"); font.pixelSize: Theme.fontSmall; color: Theme.colorTextDim }
                        SelectableText { visible: kanban.detailFailure.length > 0; Layout.fillWidth: true; text: kanban.detailFailure; color: Theme.colorError }
                    }
                }

                // ── the task body (read-only on desktop — the editing flow
                // is a recorded delta) ──
                DetailSection {
                    visible: kanban.detailBody.length > 0
                    title: qsTr("Description")
                    Layout.fillWidth: true
                    Layout.leftMargin: Theme.spaceSm
                    Layout.rightMargin: Theme.spaceSm
                    SelectableText {
                        Layout.fillWidth: true
                        text: kanban.detailBody
                    }
                }

                // ── result / summary (mobile: result ?: latestSummary) ──
                DetailSection {
                    visible: kanban.detailResult.length > 0
                    title: qsTr("Result")
                    Layout.fillWidth: true
                    Layout.leftMargin: Theme.spaceSm
                    Layout.rightMargin: Theme.spaceSm
                    SelectableText {
                        Layout.fillWidth: true
                        text: kanban.detailResult
                    }
                }
                DetailSection {
                    visible: kanban.detailSummary.length > 0
                             && kanban.detailSummary !== kanban.detailResult
                    title: qsTr("Summary")
                    Layout.fillWidth: true
                    Layout.leftMargin: Theme.spaceSm
                    Layout.rightMargin: Theme.spaceSm
                    SelectableText {
                        Layout.fillWidth: true
                        text: kanban.detailSummary
                    }
                }

                // ── inline detail error row (a failed mutation keeps the
                // page and explains — mobile revertTaskMove copy) ──
                Label {
                    visible: kanban.detailError.length > 0
                    Layout.fillWidth: true
                    Layout.leftMargin: Theme.spaceSm
                    Layout.rightMargin: Theme.spaceSm
                    text: kanban.detailError
                    wrapMode: Text.Wrap
                    color: Theme.colorError
                    font.pixelSize: Theme.fontSmall
                }

                // t_d9c20e3c: the read-only live view of the run's worker session
                // (shown only when the task has a run; the W key does the same).
                HButton {
                    Layout.leftMargin: Theme.spaceSm
                    visible: kanban.detailWorkerSession.length > 0
                    text: qsTr("Open worker session")
                    activeFocusOnTab: true
                    onClicked: root.openWorkerRequested()
                }

                // ── t_5bc81ab7: an Inbox-opened task is read-only here (its
                // board is not the selected one); the controls below are off ──
                Label {
                    visible: kanban.detailReadonly
                    Layout.fillWidth: true
                    Layout.leftMargin: Theme.spaceSm
                    Layout.rightMargin: Theme.spaceSm
                    wrapMode: Text.WordWrap
                    text: qsTr("Opened from the Inbox: read-only. Open its board to act on it.")
                    font.pixelSize: Theme.fontSmall
                    color: Theme.colorTextDim
                }

                // ── actions (the gate table's button truth; Repeater
                // renders exactly the allowed set) ──
                RowLayout {
                    Layout.fillWidth: true
                    Layout.leftMargin: Theme.spaceSm
                    Layout.rightMargin: Theme.spaceSm
                    spacing: Theme.spaceXs
                    enabled: !kanban.detailBusy && !kanban.detailReadonly

                    Repeater {
                        model: kanban.detailActionLabels.length

                        HButton {
                            id: actionButton
                            required property int index

                            text: kanban.detailActionLabels[actionButton.index]
                            activeFocusOnTab: true
                            onClicked: root.pressAction(
                                kanban.detailActionLabels[actionButton.index])
                        }
                    }
                }

                // ── the needs-input ANSWER composer (first-class flow:
                // comment + unblock in one user action) ──
                ColumnLayout {
                    visible: kanban.detailStatus === "blocked"
                             && kanban.detailQuestion.length > 0
                    Layout.fillWidth: true
                    Layout.leftMargin: Theme.spaceSm
                    Layout.rightMargin: Theme.spaceSm
                    spacing: Theme.spaceXs

                    Label {
                        text: qsTr("Answer (posted as a comment, then unblocks)")
                        font.pixelSize: Theme.fontSmall
                        font.bold: true
                        color: Theme.colorTextDim
                    }
                    SubmitTextArea {
                        id: answerArea
                        Layout.fillWidth: true
                        enabled: !kanban.detailReadonly
                        placeholderText: qsTr("Write the answer…")
                    }
                    HButton {
                        text: qsTr("Answer & unblock")
                        activeFocusOnTab: true
                        enabled: !kanban.detailBusy && answerArea.text.trim().length > 0
                        onClicked: {
                            kanban.applyAnswer(answerArea.text)
                            answerArea.clear()
                        }
                    }
                }

                // ── comments (author/body rows, mobile DiscussionTab) ──
                DetailSection {
                    title: qsTr("Comments")
                    Layout.fillWidth: true
                    Layout.leftMargin: Theme.spaceSm
                    Layout.rightMargin: Theme.spaceSm
                    ColumnLayout {
                        width: parent.width
                        height: implicitHeight
                        spacing: Theme.spaceXs

                        Label {
                            visible: kanban.detailCommentAuthors.length === 0
                            text: qsTr("No comments yet.")
                            font.pixelSize: Theme.fontSmall
                            color: Theme.colorTextDim
                        }

                        Repeater {
                            model: kanban.detailCommentAuthors.length

                            delegate: ColumnLayout {
                                id: commentRow

                                required property int index

                                width: parent ? parent.width : 0
                                spacing: 2

                                Label {
                                    text: kanban.detailCommentAuthors[commentRow.index]
                                    font.pixelSize: Theme.fontSmall
                                    font.bold: true
                                    color: Theme.colorText
                                }
                                SelectableText {
                                    Layout.fillWidth: true
                                    text: kanban.detailCommentBodies[commentRow.index]
                                    color: Theme.colorTextDim
                                }
                            }
                        }

                        SubmitTextArea {
                            id: commentArea
                            enabled: !kanban.detailReadonly
                            Layout.fillWidth: true
                            placeholderText: qsTr("Write a comment…")
                        }
                        HButton {
                            text: qsTr("Comment")
                            activeFocusOnTab: true
                            enabled: !kanban.detailBusy
                                     && commentArea.text.trim().length > 0
                            onClicked: {
                                kanban.submitComment(commentArea.text)
                                commentArea.clear()
                            }
                        }
                    }
                }

                // ── activity timeline (the KanbanEventFormatter rows) ──
                DetailSection {
                    title: qsTr("Activity")
                    Layout.fillWidth: true
                    Layout.leftMargin: Theme.spaceSm
                    Layout.rightMargin: Theme.spaceSm
                    ColumnLayout {
                        width: parent.width
                        height: implicitHeight
                        spacing: Theme.spaceXs

                        Repeater {
                            model: kanban.detailEventLabels.length

                            delegate: ColumnLayout {
                                id: eventRow

                                required property int index

                                width: parent ? parent.width : 0
                                spacing: 0

                                SelectableText {
                                    Layout.fillWidth: true
                                    text: kanban.detailEventLabels[eventRow.index]
                                    font.pixelSize: Theme.fontSmall
                                }
                                SelectableText {
                                    visible: kanban.detailEventDetails[eventRow.index].length > 0
                                    Layout.fillWidth: true
                                    text: kanban.detailEventDetails[eventRow.index]
                                    font.pixelSize: Theme.fontSmall
                                    color: Theme.colorTextDim
                                }
                            }
                        }
                    }
                }

                // ── the task-log expander (E1.3 output-tail pattern, deferred
                // fetch; read-only) ──
                ColumnLayout {
                    Layout.fillWidth: true
                    Layout.leftMargin: Theme.spaceSm
                    Layout.rightMargin: Theme.spaceSm
                    Layout.bottomMargin: Theme.spaceMd
                    spacing: Theme.spaceXs

                    RowLayout {
                        Layout.fillWidth: true
                        spacing: Theme.spaceSm

                        HButton {
                            id: logToggle
                            activeFocusOnTab: true
                            text: logExpander.visible ? qsTr("Hide worker log") : qsTr("Show worker log")
                            onClicked: {
                                logExpander.visible = !logExpander.visible
                                if (logExpander.visible)
                                    kanban.loadTaskLog()
                            }
                        }
                        // t_4379e8a5: the live, maximized log (O); it polls only there.
                        HButton {
                            id: logMaximizeButton
                            activeFocusOnTab: true
                            text: qsTr("Maximize log")
                            onClicked: root.openLogRequested()
                        }
                    }
                    Label {
                        visible: logExpander.visible
                                 && kanban.detailLogHint.length > 0
                        Layout.fillWidth: true
                        text: kanban.detailLogHint
                        wrapMode: Text.Wrap
                        font.pixelSize: Theme.fontSmall
                        color: Theme.colorTextDim
                    }
                    Rectangle {
                        id: logExpander
                        visible: false
                        Layout.fillWidth: true
                        implicitHeight: logTail.implicitHeight + 2 * Theme.spaceSm
                        radius: Theme.radiusSm
                        color: Theme.colorSurface
                        border.width: 1
                        border.color: Theme.colorBorder

                        SelectableText {
                            id: logTail
                            x: Theme.spaceSm
                            y: Theme.spaceSm
                            width: logExpander.width - 2 * Theme.spaceSm
                            text: kanban.detailLog.length > 0
                                      ? kanban.detailLog
                                      : qsTr("No worker log for this task.")
                            font.pixelSize: Theme.fontSmall
                            font.family: Theme.fontMonoFamily
                        }
                    }
                }

                Item { Layout.fillHeight: true; Layout.minimumHeight: Theme.spaceMd }
            }
        }
    }

    // ── the confirm scrim (mobile ConfirmDialog port; CronScreen's delete
    // scrim shape — the gated action NEVER fires without the confirm) ──
    Rectangle {
        id: confirmScrim
        anchors.fill: parent
        visible: root.confirmAction.length > 0
        color: Theme.colorScrim
        // The scrim takes the keyboard while open, so a focused comment box
        // never sees Backspace/Enter; the keys go to the registry instead.
        onVisibleChanged: {
            if (visible)
                forceActiveFocus()
            else
                root.forceActiveFocus()
        }
        Keys.onPressed: (event) => {
            if (shell.handleKey(event.key, event.modifiers, event.text))
                event.accepted = true
        }

        Rectangle {
            id: confirmPanel
            width: Math.min(420, confirmScrim.width - 2 * Theme.spaceLg)
            height: confirmCol.implicitHeight + 2 * Theme.spaceMd
            radius: Theme.radiusSm
            color: Theme.colorSurface
            border.width: 1
            border.color: Theme.colorBorder
            anchors.centerIn: parent

            ColumnLayout {
                id: confirmCol
                x: Theme.spaceMd
                width: confirmPanel.width - 2 * Theme.spaceMd
                y: Theme.spaceMd
                spacing: Theme.spaceSm

                Label {
                    text: root.confirmAction.length > 0
                          ? qsTr("%1 task").arg(root.confirmAction) : ""
                    font.pixelSize: Theme.fontHeading
                    font.bold: true
                    color: Theme.colorText
                }
                Label {
                    Layout.fillWidth: true
                    text: root.confirmAction.length > 0
                          ? root.confirmMessage(root.confirmAction) : ""
                    wrapMode: Text.Wrap
                    color: Theme.colorText
                }
                RowLayout {
                    Layout.fillWidth: true
                    spacing: Theme.spaceXs

                    Item { Layout.fillWidth: true; height: 1 }
                    HButton {
                        id: confirmCancel
                        text: qsTr("Cancel")
                        // Mouse only: keyboard focus stays on the scrim so
                        // Enter confirms and Esc/Backspace cancel.
                        focusPolicy: Qt.NoFocus
                        onClicked: root.confirmAction = ""
                    }
                    HButton {
                        text: root.confirmAction
                        focusPolicy: Qt.NoFocus
                        onClicked: root.confirmRun()
                    }
                }
            }
        }
    }

    // ── the Complete summary dialog (mobile CompleteTaskDialog): heading,
    // placeholder "Completion summary", hint "Stored as the task result".
    // A BLANK summary can never proceed (the button stays disabled). ──
    Rectangle {
        id: summaryScrim
        anchors.fill: parent
        visible: root.summaryOpen
        color: Theme.colorScrim
        onVisibleChanged: if (visible) summaryArea.forceActiveFocus()

        Rectangle {
            id: summaryPanel
            width: Math.min(460, summaryScrim.width - 2 * Theme.spaceLg)
            height: summaryCol.implicitHeight + 2 * Theme.spaceMd
            radius: Theme.radiusSm
            color: Theme.colorSurface
            border.width: 1
            border.color: Theme.colorBorder
            anchors.centerIn: parent

            ColumnLayout {
                id: summaryCol
                x: Theme.spaceMd
                width: summaryPanel.width - 2 * Theme.spaceMd
                y: Theme.spaceMd
                spacing: Theme.spaceSm

                Label {
                    text: root.summaryOpen ? qsTr("Complete task") : ""
                    font.pixelSize: Theme.fontHeading
                    font.bold: true
                    color: Theme.colorText
                }
                Label {
                    text: summaryArea.text.length === 0
                          ? qsTr("The completion summary is required.") : ""
                    font.pixelSize: Theme.fontSmall
                    color: Theme.colorTextDim
                }
                SubmitTextArea {
                    id: summaryArea
                    Layout.fillWidth: true
                    placeholderText: qsTr("Completion summary")
                }
                Label {
                    Layout.fillWidth: true
                    text: qsTr("Stored as the task result. Ctrl+Enter completes.")
                    font.pixelSize: Theme.fontSmall
                    color: Theme.colorTextDim
                }
                RowLayout {
                    Layout.fillWidth: true
                    spacing: Theme.spaceXs

                    Item { Layout.fillWidth: true; height: 1 }
                    HButton {
                        text: qsTr("Cancel")
                        activeFocusOnTab: true
                        onClicked: {
                            summaryArea.clear()
                            root.summaryOpen = false
                        }
                    }
                    HButton {
                        text: qsTr("Complete")
                        activeFocusOnTab: true
                        enabled: summaryArea.text.trim().length > 0
                        onClicked: {
                            kanban.applyAction("Complete", summaryArea.text)
                            summaryArea.clear()
                            root.summaryOpen = false
                        }
                    }
                }
            }
        }
    }
}
