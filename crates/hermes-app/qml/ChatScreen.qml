// Card T8 streaming chat screen: transcript (parallel Chat-bridge row
// arrays, rendered by a Repeater — protocol-notes bridge decision), composer
// (Shift+Enter sends / newline on plain Enter — native TextArea for the newline),
// interrupt + steer, session registry picker. ALL state and logic live in
// the Chat bridge (AGENTS.md: QML is dumb); this file only binds properties
// and forwards commands. Colors/fonts/spacing come exclusively from the
// Theme singleton tokens (no literals — mobile issue #622 parity).
//
// Card Q6: the composer grows with its text (1 line up to 8, then it scrolls
// inside), keys go through the Rust registry (Shift+Enter, Up/Down recall, Esc,
// Ctrl+. and the processes drawer key are all registry commands the palette
// lists), and unsent text is kept per session (chat bridge drafts).
import QtQuick
import QtQuick.Controls
import QtQuick.Dialogs
import QtQuick.Layouts

import click.mmb2.hermarchy 1.0

Item {
    id: root

    // Processes panel open state (the Drawer owns visibility; the smoke
    // drives it through this property).
    property bool processesOpen: false

    // The Chat bridge, under a name the transcript binding can reach
    // (inside `ChatTranscript { chat: chat }` the name would self-resolve).
    readonly property var bridge: chat

    // Q6 drafts: the session key the composer text belongs to ("" = the new
    // chat). restoringDraft suppresses the save while a draft is swapped in.
    property string draftKey: ""
    property bool restoringDraft: false

    // Q6 auto-grow: one line by default, up to eight lines, then the field
    // scrolls inside its scroll view (ChatComposer, card t_394fe281).
    TextMetrics {
        id: lineMetrics
        font: composer.input.font
        text: "Mg"
    }
    readonly property real composerPad: composer.input.topPadding + composer.input.bottomPadding
    readonly property real composerMinHeight: lineMetrics.height + composerPad
    readonly property real composerMaxHeight: 8 * lineMetrics.height + composerPad
    // Card t_394fe281: true once the draft is taller than the capped field
    // (the field scrolls); the screenshot harness waits on it.
    readonly property bool composerOverflowing: composer.input.contentHeight > composer.height

    // Page (re)creation: attach to the SELECTED connection profile (\"\").
    // First visit connects; later visits reconnect/re-resume as needed.
    // Chatsmoke skips it — fixture mode has no profile store and the smoke
    // must stay configuration-dir-free.
    Component.onCompleted: {
        // Q23: a picker request published before this screen existed stays shut.
        root.lastPickerRequest = chat.pickerRequest
        if (!chat.chatsmoke)
            chat.activate("")
        root.draftKey = chat.storedId
        root.restoringDraft = true
        composer.text = chat.draft(root.draftKey)
        root.restoringDraft = false
        root.reportPrompts()
    }

    // Q10: the registry's prompt keys are live only while a prompt waits, so
    // the shell learns the flag from the bridge (it survives page switches).
    function reportPrompts() {
        shell.setPromptPending(chat.promptIds.length > 0)
    }

    // Composer submission. chat.send() picks steer-vs-submit from the LIVE
    // turning mirror (Shift+Enter while a turn streams = session.steer).
    function submit() {
        var text = composer.text.trim()
        if (text.length === 0)
            return
        chat.send(text)
        composer.input.clear()
        composer.input.forceActiveFocus()
    }

    // Card t_aaa23a8e: Queue key / button — hold the text until the running
    // turn ends (chat.queue; idle, it is sent at once).
    function queue() {
        var text = composer.text.trim()
        if (text.length === 0)
            return
        chat.queue(text)
        composer.input.clear()
        composer.input.forceActiveFocus()
    }

    // Recall: the walk's text replaces the composer, caret at the end.
    function recall(text) {
        composer.text = text
        composer.cursorPosition = composer.length
    }

    // The bridge's bound session changed (open, new, first send): save the
    // composer text under the old key and load the new session's draft.
    // Q23: open a picker. The reasoning picker needs a model that takes a
    // reasoning level and no write in flight; the model picker refreshes the
    // catalog it shows.
    function openPicker(which) {
        if (which === "reasoning" && !(chat.reasoningSupported && !chat.reasoningPending))
            return
        if (which === "model")
            chat.refreshModelCatalog()
        picker.show(which)
    }

    // Q23: the last picker request the bridge published ("kind#n"); a new
    // value opens the picker once. Seeded at start so an old request stays shut.
    property string lastPickerRequest: ""

    function syncDraft() {
        if (chat.storedId === root.draftKey)
            return
        root.restoringDraft = true
        chat.setDraft(root.draftKey, composer.text)
        composer.text = chat.draft(chat.storedId)
        root.draftKey = chat.storedId
        root.restoringDraft = false
    }

    function gotoConnect() {
        for (var i = 0; i < shell.screenIds.length; ++i) {
            if (shell.screenIds[i] === "connect") {
                shell.navTo(i)
                return
            }
        }
    }

    ColumnLayout {
        anchors.fill: parent
        spacing: 0

        // ── header: title + sessions switcher + new chat + gateway chip ──
        RowLayout {
            Layout.fillWidth: true
            Layout.margins: Theme.spaceSm
            spacing: Theme.spaceSm

            Label {
                Layout.fillWidth: true
                text: chat.title.length > 0 ? chat.title : qsTr("Chat")
                elide: Text.ElideRight
                font.pixelSize: Theme.fontHeading
                font.bold: true
                color: Theme.colorText
            }
            // Q6: the button opens the same switcher as Ctrl+K — through the
            // registry, so both paths are one action.
            HToolButton {
                id: sessionsButton
                text: chat.sessionIds.length > 1
                      ? qsTr("Sessions (%1)").arg(chat.sessionIds.length)
                      : qsTr("Sessions")
                enabled: chat.sessionIds.length > 0
                activeFocusOnTab: true
                onClicked: shell.handleKey(Qt.Key_K, Qt.ControlModifier, "k")
            }
            HButton {
                text: qsTr("New chat")
                activeFocusOnTab: true
                onClicked: chat.newSession()
            }
            HButton {
                text: qsTr("Processes")
                activeFocusOnTab: true
                onClicked: root.processesOpen = true
            }
            // Chat export (mobile chat menu "Export"): session.export as
            // markdown, saved to a file the user picks.
            HButton {
                text: qsTr("Export")
                enabled: chat.storedId.length > 0
                activeFocusOnTab: true
                onClicked: chat.exportSession()
            }
            Label {
                text: chat.gatewayLabel
                color: chat.canSubmit ? Theme.colorSuccess : Theme.colorTextDim
                font.pixelSize: Theme.fontSmall
            }
        }

        ErrorState {
            Layout.fillWidth: true
            visible: chat.error.length > 0
            message: chat.error
            // The connect screen owns re-auth (T7); only a STALE chat
            // credential routes back there.
            onRetry: chat.errorAuthStale ? root.gotoConnect() : chat.reloadSessions()
            // Another window owns the chat: a retry cannot succeed, so the
            // error offers a new conversation instead.
            showRetry: !chat.errorOffersNewChat
            actionText: chat.errorAuthStale && app.tokenRefreshAllowed
                ? qsTr("Refresh session token")
                : (chat.errorOffersNewChat ? qsTr("New conversation") : "")
            // Token mode only (app.tokenRefreshAllowed, engine-decided): the
            // refresh re-mints via refresh_saved; success re-attaches the chat
            // (main.qml onConnectFinished), failure keeps the AUTH_STALE text.
            onAction: (chat.errorAuthStale && app.tokenRefreshAllowed)
                ? app.refreshSaved(app.connectedConnection)
                : chat.newSession()
        }

        Label {
            Layout.fillWidth: true
            Layout.leftMargin: Theme.spaceSm
            Layout.rightMargin: Theme.spaceSm
            visible: chat.statusLabel.length > 0
            text: chat.statusLabel
            color: Theme.colorTextDim
            font.pixelSize: Theme.fontSmall
        }

        // Live turn indicator: pulses while a turn is open and hides when it
        // ends (the Timer inside stops with visible). Compaction status wins.
        ThinkingIndicator {
            Layout.fillWidth: true
            Layout.leftMargin: Theme.spaceSm
            Layout.rightMargin: Theme.spaceSm
            visible: chat.turning && chat.statusLabel.length === 0
            label: chat.thinkingLabel
        }

        // ── token meter (E4.6): read-only strip fed by session.usage. A
        // failed usage read shows its own note here and nothing elsewhere.
        Flow {
            id: usageStrip
            visible: chat.usageLabels.length > 0 || chat.usageUnavailable
            Layout.fillWidth: true
            Layout.leftMargin: Theme.spaceSm
            Layout.rightMargin: Theme.spaceSm
            // Card t_517f88be: the strip claims exactly its own rows. A Flow
            // reports no height until its delegates lay out, so the transcript
            // slot below it used to paint over the "Est. cost" line.
            Layout.preferredHeight: visible ? implicitHeight : 0
            spacing: Theme.spaceSm

            Repeater {
                model: chat.usageLabels.length
                delegate: Label {
                    required property int index
                    text: chat.usageLabels[index] + ": " + chat.usageValues[index]
                    color: Theme.colorTextDim
                    font.pixelSize: Theme.fontSmall
                }
            }
            Label {
                visible: chat.usageUnavailable
                text: qsTr("usage unavailable")
                color: Theme.colorWarning
                font.pixelSize: Theme.fontSmall
            }
        }

        // ── transcript (card Q5): selectable rows, stick-to-bottom, jump,
        // copy, menu and registry commands live in ChatTranscript.qml ──
        ChatTranscript {
            id: transcript
            // Card t_517f88be: the transcript never paints outside its slot.
            clip: true
            // `chat` here would resolve to this object's own (required)
            // property, not the page's bridge — hence the named alias.
            chat: root.bridge
            // t_dea8565b: a switch in flight hides the previous chat's rows.
            visible: root.bridge.rowIds.length > 0 && !root.bridge.loading
            Layout.fillWidth: true
            Layout.fillHeight: true
            // t_01bee4c7: the transcript reports its keyboard focus here, and
            // Esc (no running turn) hands the keyboard back to the composer.
            // keyShell, not shell: a `shell: shell` binding would resolve to the
            // transcript's own property (the context `shell` is not an id here).
            keyShell: shell
            onLeaveRequested: composer.input.forceActiveFocus()
        }

        // t_dea8565b: shown from the moment a switch starts until the target
        // chat's history is in (the old transcript never stands in for it).
        LoadingState {
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: chat.loading
            subtitle: qsTr("Loading chat…")
        }

        EmptyState {
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: chat.rowIds.length === 0 && !chat.turning && !chat.loading
            title: chat.canSubmit ? qsTr("New chat") : qsTr("Chat offline")
            subtitle: chat.canSubmit
                      ? qsTr("Send the first message — the agent streams live.")
                      : qsTr("Connect to a dashboard on the Connect screen to start chatting.")
        }

        // ── inline approval / clarify blocks (card Q10), above the composer ──
        ChatPromptList {
            id: prompts
            shell: shell
            chat: root.bridge
            Layout.fillWidth: true
            Layout.leftMargin: Theme.spaceSm
            Layout.rightMargin: Theme.spaceSm
            Layout.topMargin: Theme.spaceSm
        }

        // ── composer (Q6): auto-grow field + Send/Stop. Shift+Enter sends (steers
        // while a turn streams), plain Enter is a newline. Only the keys the
        // composer cannot leave to the registry are forwarded here (see
        // Keys.onPressed); everything else bubbles to the shell key sink. ──
        // Q23: the model / reasoning picker, above the composer (opened by the
        // pills, Alt+M / Alt+R, or /model and /reasoning typed alone).
        ChatPicker {
            id: picker
            chat: root.bridge
            shell: shell
            Layout.fillWidth: true
            Layout.leftMargin: Theme.spaceSm
            Layout.rightMargin: Theme.spaceSm
            onClosed: (refocus) => {
                if (refocus)
                    composer.input.forceActiveFocus()
            }
        }

        // Card Q11: the slash-command popup sits right above the composer.
        SlashPopup {
            id: slashPopup
            chat: root.bridge
            text: composer.text
            active: composer.input.activeFocus
            Layout.fillWidth: true
            Layout.leftMargin: Theme.spaceSm
            Layout.rightMargin: Theme.spaceSm
            Layout.topMargin: Theme.spaceXs
            onCompleted: (text) => {
                composer.text = text
                composer.cursorPosition = composer.length
                composer.input.forceActiveFocus()
            }
            onSubmitRequested: root.submit()
        }

        // ── composer pills (Q23; mobile ComposerToolbar's model + reasoning
        // pill). The model side shows the session's model (live session.usage
        // and the /model echo) and opens the model picker; the reasoning side
        // shows the level, says "No reasoning" for a model without it (and is
        // disabled then), and opens the reasoning picker. Both are Tab stops.
        RowLayout {
            Layout.fillWidth: true
            Layout.leftMargin: Theme.spaceSm
            Layout.rightMargin: Theme.spaceSm
            spacing: Theme.spaceSm

            HButton {
                id: modelPill
                objectName: "composerModel"
                activeFocusOnTab: true
                Layout.maximumWidth: parent.width * 0.6
                text: chat.modelLabel.length > 0
                      ? (chat.modelIsDefault ? qsTr("Model: %1 (default)").arg(chat.modelLabel)
                                             : qsTr("Model: %1").arg(chat.modelLabel))
                      : qsTr("Model")
                onClicked: root.openPicker("model")
            }
            HButton {
                id: reasoningPill
                objectName: "composerReasoning"
                activeFocusOnTab: true
                enabled: chat.reasoningSupported && !chat.reasoningPending && chat.canSubmit
                text: chat.reasoningSupported ? qsTr("Reasoning: %1").arg(chat.reasoningLabel)
                                              : chat.reasoningLabel
                onClicked: root.openPicker("reasoning")
            }
            Item {
                Layout.fillWidth: true
            }
        }

        RowLayout {
            Layout.fillWidth: true
            Layout.margins: Theme.spaceSm
            spacing: Theme.spaceSm

            ChatComposer {
                id: composer
                Layout.fillWidth: true
                Layout.preferredHeight: Math.min(root.composerMaxHeight,
                                                 Math.max(root.composerMinHeight,
                                                          composer.input.contentHeight + root.composerPad))
                Layout.maximumHeight: root.composerMaxHeight
                chat: root.bridge
                shell: shell
                slashOpen: slashPopup.open
                draftKey: root.draftKey
                restoringDraft: root.restoringDraft
                placeholderText: chat.turning
                                 ? qsTr("Steer the running turn… (Shift+Enter steer, Alt+Enter queue, Esc interrupts)")
                                 : chat.canSubmit
                                   ? qsTr("Message the agent… (Shift+Enter send, Enter newline)")
                                   : qsTr("Connect a dashboard to chat")
            }
            HButton {
                visible: chat.turning
                text: qsTr("Queue")
                activeFocusOnTab: true
                enabled: composer.text.trim().length > 0
                onClicked: root.queue()
            }
            HButton {
                visible: chat.turning
                text: qsTr("Stop")
                activeFocusOnTab: true
                onClicked: chat.interrupt()
            }
            HButton {
                visible: !chat.turning
                text: qsTr("Send")
                activeFocusOnTab: true
                onClicked: root.submit()
            }
        }
    }

    // Chat export: the bridge has a finished export waiting; the save dialog
    // starts at its suggested file and hands the chosen URL back. Cancelling
    // drops the waiting export.
    Connections {
        target: chat
        function onExportReady() {
            exportDialog.currentFile = chat.exportUrl
            exportDialog.open()
        }
    }

    FileDialog {
        id: exportDialog
        title: qsTr("Export chat")
        fileMode: FileDialog.SaveFile
        nameFilters: [qsTr("Markdown (*.md)"), qsTr("All files (*)")]
        onAccepted: chat.saveExport(selectedFile.toString())
        onRejected: chat.saveExport("")
    }

    // Registry shortcut `chat.focus_composer` (T6) — the composer takes focus.
    Connections {
        target: shell
        function onComposerFocusRequested() {
            composer.input.forceActiveFocus()
        }
    }

    // Chat-scope registry commands (Q5 transcript + Q6 composer/chat keys).
    // The registry emits them only while this screen is current; the
    // composer-only ones check that the composer holds focus.
    Connections {
        target: shell
        function onChatCommandRequested(command) {
            // Card Q11: the slash popup's keys first (open popup only).
            if (slashPopup.command(command))
                return
            // Q23: the open picker's keys first (open picker only).
            if (picker.command(command))
                return
            switch (command) {
            case "chat.send":
                if (composer.input.activeFocus)
                    root.submit()
                break
            case "chat.queue":
                // Idle, the engine sends it at once (same as Send).
                if (composer.input.activeFocus)
                    root.queue()
                break
            case "chat.recall_prev":
                if (composer.input.activeFocus)
                    root.recall(chat.recallPrevious())
                break
            case "chat.recall_next":
                if (composer.input.activeFocus)
                    root.recall(chat.recallNext())
                break
            case "chat.escape":
                // Esc interrupts a running turn; otherwise it hands the
                // keyboard to the transcript.
                if (chat.turning)
                    chat.interrupt()
                else
                    transcript.flick.forceActiveFocus()
                break
            case "chat.interrupt":
                if (chat.turning)
                    chat.interrupt()
                break
            case "chat.prompt_escape":
                // Card Q10b: Esc leaves a batch answer box; with no box
                // focused it is the chat escape (interrupt, else transcript).
                if (!prompts.command(command)) {
                    if (chat.turning)
                        chat.interrupt()
                    else
                        transcript.flick.forceActiveFocus()
                }
                break
            case "chat.toggle_processes":
                root.processesOpen = !root.processesOpen
                break
            case "chat.model_picker":
                root.openPicker("model")
                break
            case "chat.reasoning_picker":
                root.openPicker("reasoning")
                break
            default:
                // Q10 prompt commands run on the inline blocks first; any
                // other chat command is the transcript's. A command neither
                // takes is declined, so the shell reports the key unhandled
                // (card t_517f88be).
                if (!prompts.command(command) && !transcript.command(command))
                    shell.declineKey()
                break
            }
        }
    }

    // The bound session changed: swap the composer draft (Q6).
    Connections {
        target: chat
        function onChatChanged() {
            root.syncDraft()
            root.reportPrompts()
            // Q23: a typed /model or /reasoning opens its picker; an open
            // picker re-reads its rows (the catalog or the level set arrived).
            if (chat.pickerRequest !== root.lastPickerRequest) {
                root.lastPickerRequest = chat.pickerRequest
                const which = chat.pickerRequest.split("#")[0]
                if (which === "model" || which === "reasoning")
                    root.openPicker(which)
            }
            if (picker.open)
                picker.reload()
        }
    }

    // Q23: the registry's picker keys are live only while a picker is open.
    Connections {
        target: picker
        function onOpenChanged() {
            shell.setPickerOpen(picker.open)
        }
    }

    // Card Q11: the registry's slash keys are live only while the popup is
    // open, so the shell learns the flag here (and drops it on leave).
    Connections {
        target: slashPopup
        function onOpenChanged() {
            shell.setSlashOpen(slashPopup.open)
        }
    }
    Component.onDestruction: {
        shell.setSlashOpen(false)
        shell.setPickerOpen(false)
    }

    // Card Q11 (screenshot / demo staging): put `text` in the composer with
    // focus, which opens the slash popup for a command prefix.
    readonly property bool slashPopupOpen: slashPopup.open

    // Card t_01bee4c7: the keyboard goes to the transcript (the capture's
    // `--keys` staging; Esc does the same from the composer). The capture
    // waits on transcriptFocused: focus lands once the window is active.
    readonly property bool transcriptFocused: transcript.flick.activeFocus
    function focusTranscript() {
        transcript.flick.forceActiveFocus()
    }
    // Q23 capture staging (Screenshot.qml `--picker`): open a picker by kind.
    readonly property bool pickerOpen: picker.open
    function openPickerForCapture(which) {
        openPicker(which)
    }

    function stageComposer(text) {
        composer.text = text
        composer.cursorPosition = composer.length
        composer.input.forceActiveFocus()
    }

    // ── processes panel (E1.3): the chat-attached side list ──
    // A Drawer anchored right (card allows sheet-or-side-list; the drawer
    // chrome is the desktop-native shape). The panel owns its triggers and
    // binds the chat bridge itself.
    Drawer {
        id: processDrawer
        edge: Qt.RightEdge
        width: Math.min(processesPanel.implicitWidth, root.width)
        height: root.height
        visible: root.processesOpen

        ProcessesPanel {
            id: processesPanel
            anchors.fill: parent
        }
        Connections {
            target: processesPanel
            function onClosed() {
                root.processesOpen = false
            }
        }
    }
}
