// t_4379e8a5: the maximized live view of a kanban worker's raw log. It fills
// the window over the kanban page; the card title stays at the top. The text,
// follow state, tail and truncation note all come from the Kanban engine
// (kanban.logText, kanban.logFollow, kanban.logFull, kanban.logNote); this
// file only draws them and runs the follow timer.
//
// Polling: the timer runs only while the view is visible AND follow mode is
// on. Leaving the view (Back or Esc) stops it at once, because the timer's
// `running` binding drops with `visible`.
//
// Scrolling: the view stays pinned to the bottom while the user has not
// scrolled up. Scrolling up pauses the auto-scroll and shows "Jump to latest".
// The text is re-set only when the engine's `logRev` moves (a real change),
// so a poll that found the same log does not re-render.
// Colors, fonts and spacing come from the Theme singleton only.
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

Rectangle {
    id: root

    // The page closes the view (it also clears the shell's KanbanLog scope).
    signal backRequested()

    // Whether the log is scrolled to its end (a user scroll-up pauses this).
    readonly property bool atBottom: flick.contentY
                                     >= Math.max(0, flick.contentHeight - flick.height) - 4

    // The smoke driver reads the scroll state through these.
    readonly property var scroller: flick
    readonly property var followButton: followBtn
    readonly property var fullButton: fullBtn
    readonly property var jumpButton: jumpBtn

    color: Theme.colorBackground
    visible: kanban.logMaximized

    // The revision last shown; a new open starts again from the engine's 0.
    property int shownRev: -1

    onVisibleChanged: {
        if (!visible) {
            logText.text = ""
            root.shownRev = -1
        }
    }

    function jumpToLatest() {
        flick.contentY = Math.max(0, flick.contentHeight - flick.height)
    }

    // Re-set the text on a real change. The scroll decision is taken from the
    // geometry BEFORE the new text lays out: at the end → stay pinned.
    function applyLogText() {
        const pinned = root.atBottom
        logText.text = kanban.logText
        if (pinned)
            Qt.callLater(root.jumpToLatest)
    }

    // The engine's change counter rides the kanban snapshot; the text is set
    // only when the counter moved, so an unchanged poll never re-renders.
    Connections {
        target: kanban
        function onKanbanChanged() {
            if (!root.visible || kanban.logRev === root.shownRev)
                return
            root.shownRev = kanban.logRev
            root.applyLogText()
        }
    }

    // The follow timer: one engine poll per tick while following.
    Timer {
        id: pollTimer
        interval: 2500
        repeat: true
        running: root.visible && kanban.logFollow
        onTriggered: kanban.logTick()
    }

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: Theme.spaceMd
        spacing: Theme.spaceSm

        // The card title stays visible at the top.
        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.spaceSm

            Text {
                text: qsTr("Worker log")
                color: Theme.colorText
                font.pixelSize: Theme.fontHeading
            }
            Text {
                Layout.fillWidth: true
                text: kanban.detailTitle
                color: Theme.colorTextDim
                font.pixelSize: Theme.fontSmall
                elide: Text.ElideRight
            }
            Text {
                text: kanban.logFollow ? qsTr("Following") : qsTr("Paused")
                color: Theme.colorTextDim
                font.pixelSize: Theme.fontSmall
            }
            HButton {
                id: backBtn
                text: qsTr("Back")
                activeFocusOnTab: true
                onClicked: root.backRequested()
            }
        }

        // The size and the window the view shows, with the two tail controls.
        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.spaceSm

            Text {
                Layout.fillWidth: true
                text: kanban.logMeta
                color: Theme.colorTextDim
                font.family: Theme.fontMonoFamily
                font.pixelSize: Theme.fontSmall
                elide: Text.ElideRight
            }
            HButton {
                id: followBtn
                text: kanban.logFollow ? qsTr("Stop following") : qsTr("Follow")
                activeFocusOnTab: true
                onClicked: kanban.setLogFollow(!kanban.logFollow)
            }
            HButton {
                id: fullBtn
                text: kanban.logFull ? qsTr("Show last 16 KiB") : qsTr("Load full log")
                activeFocusOnTab: true
                onClicked: kanban.setLogFull(!kanban.logFull)
            }
        }

        // The gateway's truncation note (empty when the log is whole).
        Text {
            visible: kanban.logNote.length > 0
            Layout.fillWidth: true
            text: kanban.logNote
            wrapMode: Text.Wrap
            color: Theme.colorTextDim
            font.pixelSize: Theme.fontSmall
        }

        // The log itself: a read-only, selectable, scrolling text.
        Rectangle {
            Layout.fillWidth: true
            Layout.fillHeight: true
            color: Theme.colorSurface
            border.width: 1
            border.color: Theme.colorBorder

            Flickable {
                SmoothWheelHandler { flickable: flick }
                id: flick
                anchors.fill: parent
                anchors.margins: Theme.spaceSm
                clip: true
                contentWidth: width
                contentHeight: logText.paintedHeight
                boundsBehavior: Flickable.StopAtBounds

                ScrollBar.vertical: ScrollBar {
                    policy: ScrollBar.AsNeeded
                }

                TextEdit {
                    id: logText
                    width: flick.width
                    readOnly: true
                    selectByMouse: true
                    wrapMode: TextEdit.WrapAnywhere
                    color: Theme.colorText
                    font.family: Theme.fontMonoFamily
                    font.pixelSize: Theme.fontSmall
                    text: ""
                }
            }

            // Shown while scrolled up: the auto-scroll is paused.
            HButton {
                id: jumpBtn
                visible: !root.atBottom && logText.text.length > 0
                anchors.right: parent.right
                anchors.bottom: parent.bottom
                anchors.margins: Theme.spaceSm
                text: qsTr("Jump to latest")
                activeFocusOnTab: true
                onClicked: root.jumpToLatest()
            }
        }
    }
}
