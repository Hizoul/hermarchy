// Card Q5 transcript view: the scrollable message list shared by ChatScreen
// and the chat smoke. Owns the scroll policy (stick-to-bottom that unsticks
// on ANY upward scroll, restick at the end, "Jump to latest" with a count),
// the clipboard (a hidden TextEdit carries the copy — Qt 6 QML has no
// clipboard object, settings/keys.qml pattern), the right-click menu and the
// registry commands (PgUp/PgDn, Ctrl+Home/End, Ctrl+Shift+C) delivered by the
// shell as command strings. Rows live in ChatRow.qml.
//
// The Flickable is NOT drag-scrollable (interactive: false): a mouse drag over
// text selects it. Scrolling = wheel (KanbanWheelScroll), scrollbar, keys.
import QtQuick
import QtQuick.Controls

import com.m57.rustyhermes 1.0

Item {
    id: root

    // The Chat bridge object (rows + turn state).
    required property var chat

    // ── scroll policy ──
    // stick: follow the stream. Any upward scroll clears it; reaching the
    // end sets it again. unstuckRows: transcript length when it cleared, so
    // the jump button can count the messages that arrived since.
    property bool stick: true
    // Card t_3db6ec4f: rows open expanded (raw payload visible). Set only by
    // the `--tool-open` capture flag; a click still toggles a row.
    property bool toolsOpen: Qt.application.arguments.indexOf("--tool-open") >= 0
    property int unstuckRows: 0
    property bool autoFollow: false
    property real lastY: 0
    readonly property int newSinceUnstick: stick ? 0
                                                 : Math.max(0, chat.rowIds.length - unstuckRows)
    readonly property bool jumpVisible: !stick && chat.rowIds.length > 0

    // Exposed for the smoke driver and the screen command routing.
    readonly property alias flick: flick

    function maxY() {
        return Math.max(0, flick.contentHeight - flick.height)
    }

    function scrollToEnd() {
        autoFollow = true
        flick.contentY = maxY()
        lastY = flick.contentY
        autoFollow = false
    }

    function onScrolled() {
        if (autoFollow) {
            lastY = flick.contentY
            return
        }
        if (flick.contentY < lastY - 0.5 && stick) {
            stick = false
            unstuckRows = chat.rowIds.length
        }
        if (!stick && flick.contentY >= maxY() - 2)
            stick = true
        lastY = flick.contentY
    }

    function jumpToLatest() {
        stick = true
        unstuckRows = 0
        scrollToEnd()
    }

    function scrollTop() {
        // An upward move: the scroll handler unsticks it.
        flick.contentY = 0
    }

    function pageBy(direction) {
        var target = flick.contentY + direction * flick.height * 0.9
        flick.contentY = Math.max(0, Math.min(maxY(), target))
    }

    // ── clipboard + toast ──
    // Qt 6 QML has no clipboard object: a hidden TextEdit carries the copy.
    TextEdit {
        id: clipboardCarrier
        visible: false
    }

    function copyText(text) {
        clipboardCarrier.text = text
        clipboardCarrier.selectAll()
        clipboardCarrier.copy()
        toast.show(qsTr("Copied"))
    }

    // The raw text of the newest agent message, or "" when there is none.
    function lastAgentText() {
        for (var i = chat.rowKinds.length - 1; i >= 0; --i) {
            if (chat.rowKinds[i] === "agent")
                return chat.rowRaws[i]
        }
        return ""
    }

    function copyLastAgent() {
        var text = lastAgentText()
        if (text.length > 0)
            copyText(text)
        return text
    }

    // ── right-click menu over any selectable body ──
    property var menuEdit: null
    property string menuRaw: ""

    function openMenu(edit, raw, x, y) {
        menuEdit = edit
        menuRaw = raw
        contextMenu.popup(edit, x, y)
    }

    HMenu {
        id: contextMenu
        HMenuItem {
            text: qsTr("Copy")
            enabled: root.menuEdit !== null && root.menuEdit.selectedText.length > 0
            onTriggered: root.menuEdit.copy()
        }
        HMenuItem {
            text: qsTr("Copy message")
            enabled: root.menuRaw.length > 0
            onTriggered: root.copyText(root.menuRaw)
        }
        HMenuItem {
            text: qsTr("Select all")
            enabled: root.menuEdit !== null
            onTriggered: root.menuEdit.selectAll()
        }
    }

    // ── registry commands (chat scope; ChatScreen forwards the shell
    // signal here). Names are shortcuts::chat_command_name. ──
    function command(name) {
        switch (name) {
        case "chat.page_up": pageBy(-1); return true
        case "chat.page_down": pageBy(1); return true
        case "chat.scroll_top": scrollTop(); return true
        case "chat.scroll_bottom": jumpToLatest(); return true
        case "chat.copy_last_agent": copyLastAgent(); return true
        default: return false  // card t_517f88be: declined, the key goes on
        }
    }

    // ── the transcript ──
    Flickable {
        id: flick
        anchors.fill: parent
        clip: true
        // Mouse drags select text; only wheel, scrollbar and keys scroll.
        interactive: false
        boundsBehavior: Flickable.StopAtBounds
        contentWidth: width
        contentHeight: column.height + 2 * Theme.spaceSm

        onContentYChanged: root.onScrolled()
        onContentHeightChanged: if (root.stick) root.scrollToEnd()
        onHeightChanged: if (root.stick) root.scrollToEnd()

        KanbanWheelScroll { flick: flick }

        ScrollBar.vertical: HScrollBar {
            policy: ScrollBar.AlwaysOn
        }

        Column {
            id: column
            x: Theme.spaceSm
            y: Theme.spaceSm
            width: flick.width - 2 * Theme.spaceSm
            spacing: Theme.spaceMd

            Repeater {
                id: rowRepeater
                model: root.chat.rowIds.length

                delegate: ChatRow {
                    chat: root.chat
                    transcript: root
                }
            }
        }
    }

    // The ChatRow for transcript index `i` (null when not laid out yet).
    // The smoke reads the selectable TextEdit through row.bodyEdit().
    function rowAt(i) {
        return rowRepeater.itemAt(i)
    }

    // Lay the rows out now: a window that is never shown (the chat smoke)
    // has not run the polish pass that sizes the column yet.
    function settle() {
        column.forceLayout()
    }

    // ── "Copied" toast (bottom-center, short) ──
    Rectangle {
        id: toast
        visible: opacity > 0
        opacity: 0
        anchors.horizontalCenter: parent.horizontalCenter
        anchors.bottom: parent.bottom
        anchors.bottomMargin: Theme.spaceSm
        width: toastText.implicitWidth + 2 * Theme.spaceSm
        height: toastText.implicitHeight + 2 * Theme.spaceXs
        color: Theme.colorTooltipBackground
        border.width: Theme.borderWidth
        border.color: Theme.colorTooltipBorder

        property string message: ""

        function show(text) {
            message = text
            opacity = 1
            hideTimer.restart()
        }

        Text {
            id: toastText
            anchors.centerIn: parent
            text: toast.message
            color: Theme.colorTooltipText
            font.pixelSize: Theme.fontSmall
        }
        Timer {
            id: hideTimer
            interval: 1200
            onTriggered: toast.opacity = 0
        }
    }

    // ── "↓ Jump to latest" (bottom-right, while unstuck) ──
    HButton {
        id: jumpButton
        visible: root.jumpVisible
        anchors.right: parent.right
        anchors.bottom: parent.bottom
        anchors.rightMargin: Theme.spaceMd
        anchors.bottomMargin: Theme.spaceMd
        text: root.newSinceUnstick > 0
              ? qsTr("↓ Jump to latest (%1 new)").arg(root.newSinceUnstick)
              : qsTr("↓ Jump to latest")
        activeFocusOnTab: true
        onClicked: root.jumpToLatest()
    }
}
