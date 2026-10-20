// Card T8 streaming chat screen: transcript (parallel Chat-bridge row
// arrays, rendered by a Repeater — protocol-notes bridge decision), composer
// (Enter sends / Shift+Enter newline — native TextArea for the newline),
// interrupt + steer, session registry picker. ALL state and logic live in
// the Chat bridge (AGENTS.md: QML is dumb); this file only binds properties
// and forwards commands. Colors/fonts/spacing come exclusively from the
// Theme singleton tokens (no literals — mobile issue #622 parity).
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

import com.m57.rustyhermes 1.0

Item {
    id: root

    // Processes panel open state (the Drawer owns visibility; the smoke
    // drives it through this property).
    property bool processesOpen: false

    // The Chat bridge, under a name the transcript binding can reach
    // (inside `ChatTranscript { chat: chat }` the name would self-resolve).
    readonly property var bridge: chat

    // Page (re)creation: attach to the SELECTED connection profile ("").
    // First visit connects; later visits reconnect/re-resume as needed.
    // Chatsmoke skips it — fixture mode has no profile store and the smoke
    // must stay configuration-dir-free.
    Component.onCompleted: if (!chat.chatsmoke) chat.activate("")

    // Composer submission. chat.send() picks steer-vs-submit from the LIVE
    // turning mirror (Enter while a turn streams = session.steer).
    function submit() {
        var text = composer.text.trim()
        if (text.length === 0)
            return
        chat.send(text)
        composer.clear()
        composer.forceActiveFocus()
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

        // ── header: title + sessions picker + new chat + gateway chip ──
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
            HToolButton {
                id: sessionsButton
                text: chat.sessionIds.length > 1
                      ? qsTr("Sessions (%1)").arg(chat.sessionIds.length)
                      : qsTr("Sessions")
                enabled: chat.sessionIds.length > 0
                activeFocusOnTab: true
                onClicked: sessionMenu.popup(sessionsButton, 0, sessionsButton.height)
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
            Label {
                text: chat.gatewayLabel
                color: chat.canSubmit ? Theme.colorSuccess : Theme.colorTextDim
                font.pixelSize: Theme.fontSmall
            }
        }

        HMenu {
            id: sessionMenu
            Repeater {
                model: chat.sessionIds.length
                delegate: HMenuItem {
                    required property int index
                    text: chat.sessionTitles[index].length > 0
                          ? chat.sessionTitles[index]
                          : qsTr("Untitled session")
                    onTriggered: chat.openSession(chat.sessionIds[index])
                }
            }
        }

        ErrorState {
            Layout.fillWidth: true
            visible: chat.error.length > 0
            message: chat.error
            // The connect screen owns re-auth (T7); only a STALE chat
            // credential routes back there.
            onRetry: chat.errorAuthStale ? root.gotoConnect() : chat.reloadSessions()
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

        // ── token meter (E4.6): read-only strip fed by session.usage. A
        // failed usage read shows its own note here and nothing elsewhere.
        Flow {
            id: usageStrip
            visible: chat.usageLabels.length > 0 || chat.usageUnavailable
            Layout.fillWidth: true
            Layout.leftMargin: Theme.spaceSm
            Layout.rightMargin: Theme.spaceSm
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
            // `chat` here would resolve to this object's own (required)
            // property, not the page's bridge — hence the named alias.
            chat: root.bridge
            visible: root.bridge.rowIds.length > 0
            Layout.fillWidth: true
            Layout.fillHeight: true
        }

        EmptyState {
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: chat.rowIds.length === 0 && !chat.turning
            title: chat.canSubmit ? qsTr("New chat") : qsTr("Chat offline")
            subtitle: chat.canSubmit
                      ? qsTr("Send the first message — the agent streams live.")
                      : qsTr("Connect to a dashboard on the Connect screen to start chatting.")
        }

        // ── composer: Enter sends / Shift+Enter newline (native TextArea);
        // while a turn streams, Enter STEERS and Stop seals the partial ──
        RowLayout {
            Layout.fillWidth: true
            Layout.margins: Theme.spaceSm
            spacing: Theme.spaceSm

            HTextArea {
                id: composer
                Layout.fillWidth: true
                wrapMode: TextArea.Wrap
                activeFocusOnTab: true
                placeholderText: chat.turning
                                 ? qsTr("Steer the running turn…")
                                 : chat.canSubmit
                                   ? qsTr("Message the agent…")
                                   : qsTr("Connect a dashboard to chat")
                Keys.onPressed: (event) => {
                    if ((event.key === Qt.Key_Return || event.key === Qt.Key_Enter)
                            && (event.modifiers & Qt.ShiftModifier) === 0) {
                        event.accepted = true
                        root.submit()
                        return
                    }
                    // Q5: PgUp/PgDn scroll the transcript from an EMPTY
                    // composer (a typed draft keeps them for the caret).
                    if ((event.key === Qt.Key_PageUp || event.key === Qt.Key_PageDown)
                            && composer.text.length === 0) {
                        if (shell.handleKey(event.key, event.modifiers, event.text))
                            event.accepted = true
                    }
                }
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

    // Registry shortcut `chat.focus_composer` (T6) — the composer takes focus.
    Connections {
        target: shell
        function onComposerFocusRequested() {
            composer.forceActiveFocus()
        }
    }

    // Q5 chat-scope commands (PgUp/PgDn, Ctrl+Home/End, Ctrl+Shift+C) run on
    // the transcript; the registry only emits them while this screen is current.
    Connections {
        target: shell
        function onChatCommandRequested(command) {
            transcript.command(command)
        }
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