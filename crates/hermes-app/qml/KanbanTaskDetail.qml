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

import com.m57.rustyhermes 1.0

Item {
    id: root

    // The pushed task id (set via StackView push(component, properties) —
    // a REQUIRED property is silently rejected there and destroys the
    // item on this Qt; a plain property writes fine before
    // Component.onCompleted).
    property string taskId: ""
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
    Component.onCompleted: kanban.openTask(root.taskId)

    Keys.onPressed: (event) => {
        if (event.key === Qt.Key_Escape) {
            root.backRequested()
            event.accepted = true
        }
    }

    // The confirm-scrim's pending action (local presentational state; the
    // engine re-gates the same matrix).
    property string confirmAction: ""
    // The summary dialog is a Complete-only gate.
    property bool summaryOpen: false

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
            onRetry: kanban.openTask(kanban.detailTaskId)
        }

        HScrollView {
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: kanban.detailTitle.length > 0
            contentWidth: width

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
                        Label {
                            Layout.fillWidth: true
                            text: kanban.detailQuestion
                            wrapMode: Text.Wrap
                            color: Theme.colorText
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
                HGroupBox {
                    title: qsTr("Details")
                    Layout.fillWidth: true
                    Layout.leftMargin: Theme.spaceSm
                    Layout.rightMargin: Theme.spaceSm
                    GridLayout {
                        width: parent.width
                        columns: 2
                        columnSpacing: Theme.spaceMd
                        rowSpacing: Theme.spaceXs

                        Label { text: qsTr("Status"); font.pixelSize: Theme.fontSmall; color: Theme.colorTextDim }
                        Label { text: kanban.detailStatus; font.bold: true; color: Theme.colorText }
                        Label { visible: kanban.detailAssignee.length > 0; text: qsTr("Assignee"); font.pixelSize: Theme.fontSmall; color: Theme.colorTextDim }
                        Label { visible: kanban.detailAssignee.length > 0; text: kanban.detailAssignee; color: Theme.colorText }
                        Label { visible: kanban.detailPriority.length > 0; text: qsTr("Priority"); font.pixelSize: Theme.fontSmall; color: Theme.colorTextDim }
                        Label { visible: kanban.detailPriority.length > 0; text: kanban.detailPriority; color: Theme.colorWarning }
                        Label { visible: kanban.detailLinks.length > 0; text: qsTr("Links"); font.pixelSize: Theme.fontSmall; color: Theme.colorTextDim }
                        Label { visible: kanban.detailLinks.length > 0; text: kanban.detailLinks; color: Theme.colorText }
                        Label { visible: kanban.detailFailure.length > 0; text: qsTr("Last failure"); font.pixelSize: Theme.fontSmall; color: Theme.colorTextDim }
                        Label { visible: kanban.detailFailure.length > 0; Layout.fillWidth: true; text: kanban.detailFailure; wrapMode: Text.Wrap; color: Theme.colorError }
                    }
                }

                // ── the task body (read-only on desktop — the editing flow
                // is a recorded delta) ──
                HGroupBox {
                    visible: kanban.detailBody.length > 0
                    title: qsTr("Description")
                    Layout.fillWidth: true
                    Layout.leftMargin: Theme.spaceSm
                    Layout.rightMargin: Theme.spaceSm
                    Label {
                        width: parent.width
                        text: kanban.detailBody
                        wrapMode: Text.Wrap
                        color: Theme.colorText
                    }
                }

                // ── result / summary (mobile: result ?: latestSummary) ──
                HGroupBox {
                    visible: kanban.detailResult.length > 0
                    title: qsTr("Result")
                    Layout.fillWidth: true
                    Layout.leftMargin: Theme.spaceSm
                    Layout.rightMargin: Theme.spaceSm
                    Label {
                        width: parent.width
                        text: kanban.detailResult
                        wrapMode: Text.Wrap
                        color: Theme.colorText
                    }
                }
                HGroupBox {
                    visible: kanban.detailSummary.length > 0
                             && kanban.detailSummary !== kanban.detailResult
                    title: qsTr("Summary")
                    Layout.fillWidth: true
                    Layout.leftMargin: Theme.spaceSm
                    Layout.rightMargin: Theme.spaceSm
                    Label {
                        width: parent.width
                        text: kanban.detailSummary
                        wrapMode: Text.Wrap
                        color: Theme.colorText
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

                // ── actions (the gate table's button truth; Repeater
                // renders exactly the allowed set) ──
                RowLayout {
                    Layout.fillWidth: true
                    Layout.leftMargin: Theme.spaceSm
                    Layout.rightMargin: Theme.spaceSm
                    spacing: Theme.spaceXs
                    enabled: !kanban.detailBusy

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
                    HTextArea {
                        id: answerArea
                        Layout.fillWidth: true
                        placeholderText: qsTr("Write the answer…")
                        wrapMode: TextEdit.Wrap
                        activeFocusOnTab: true
                        color: Theme.colorText
                        placeholderTextColor: Theme.colorTextDim
                        selectByMouse: true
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
                HGroupBox {
                    title: qsTr("Comments")
                    Layout.fillWidth: true
                    Layout.leftMargin: Theme.spaceSm
                    Layout.rightMargin: Theme.spaceSm
                    ColumnLayout {
                        width: parent.width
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
                                Label {
                                    Layout.fillWidth: true
                                    text: kanban.detailCommentBodies[commentRow.index]
                                    wrapMode: Text.Wrap
                                    color: Theme.colorTextDim
                                }
                            }
                        }

                        HTextArea {
                            id: commentArea
                            Layout.fillWidth: true
                            placeholderText: qsTr("Write a comment…")
                            wrapMode: TextEdit.Wrap
                            activeFocusOnTab: true
                            color: Theme.colorText
                            placeholderTextColor: Theme.colorTextDim
                            selectByMouse: true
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
                HGroupBox {
                    title: qsTr("Activity")
                    Layout.fillWidth: true
                    Layout.leftMargin: Theme.spaceSm
                    Layout.rightMargin: Theme.spaceSm
                    ColumnLayout {
                        width: parent.width
                        spacing: Theme.spaceXs

                        Repeater {
                            model: kanban.detailEventLabels.length

                            delegate: ColumnLayout {
                                id: eventRow

                                required property int index

                                width: parent ? parent.width : 0
                                spacing: 0

                                Label {
                                    text: kanban.detailEventLabels[eventRow.index]
                                    font.pixelSize: Theme.fontSmall
                                    color: Theme.colorText
                                }
                                Label {
                                    visible: kanban.detailEventDetails[eventRow.index].length > 0
                                    text: kanban.detailEventDetails[eventRow.index]
                                    wrapMode: Text.Wrap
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

                        Label {
                            id: logTail
                            x: Theme.spaceSm
                            y: Theme.spaceSm
                            width: logExpander.width - 2 * Theme.spaceSm
                            text: kanban.detailLog.length > 0
                                      ? kanban.detailLog
                                      : qsTr("No worker log for this task.")
                            wrapMode: Text.Wrap
                            font.pixelSize: Theme.fontSmall
                            font.family: Theme.fontMonoFamily
                            color: Theme.colorText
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
                        activeFocusOnTab: true
                        onClicked: root.confirmAction = ""
                    }
                    HButton {
                        text: root.confirmAction
                        activeFocusOnTab: true
                        onClicked: {
                            kanban.applyAction(root.confirmAction, "")
                            root.confirmAction = ""
                        }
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
                HTextArea {
                    id: summaryArea
                    Layout.fillWidth: true
                    placeholderText: qsTr("Completion summary")
                    wrapMode: TextEdit.Wrap
                    activeFocusOnTab: true
                    color: Theme.colorText
                    placeholderTextColor: Theme.colorTextDim
                    selectByMouse: true
                }
                Label {
                    Layout.fillWidth: true
                    text: qsTr("Stored as the task result.")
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
