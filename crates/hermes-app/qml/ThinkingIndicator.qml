// Live turn indicator: three pulsing squares beside a label ("Thinking…" or
// "Running <tool>…", computed in Rust as Chat.thinkingLabel). The pulse is a
// Timer that advances a phase; each square fades with a NumberAnimation on
// opacity, so no frame changes layout. Colors and sizes come from Theme only.
// The owner sets `visible` to the turn state, so the timer stops when the
// turn ends.
import QtQuick

import click.mmb2.hermarchy 1.0

Item {
    id: root

    // Label text (Rust-owned wording; empty hides the text, keeps the dots).
    property string label: ""

    // Reduced motion: the app has no setting for it yet, so this stays false
    // unless a caller binds it. When true the dots hold still at full opacity.
    property bool reducedMotion: false

    readonly property bool animating: visible && !reducedMotion
    readonly property int dotCount: 3
    property int phase: 0

    implicitWidth: dots.width + labelText.implicitWidth + Theme.spaceSm
    implicitHeight: Math.max(dots.height, labelText.implicitHeight)

    Timer {
        interval: 320
        repeat: true
        running: root.animating
        onTriggered: root.phase = (root.phase + 1) % root.dotCount
    }

    Row {
        id: dots
        anchors.verticalCenter: parent.verticalCenter
        spacing: Theme.spaceXs

        Repeater {
            model: root.dotCount
            delegate: Rectangle {
                id: dot
                required property int index
                width: Theme.spaceSm
                height: Theme.spaceSm
                anchors.verticalCenter: parent.verticalCenter
                color: Theme.colorAccent
                opacity: !root.animating ? 1.0
                         : root.phase === dot.index ? 1.0 : 0.25
                Behavior on opacity {
                    NumberAnimation { duration: 260; easing.type: Easing.InOutQuad }
                }
            }
        }
    }

    Text {
        id: labelText
        anchors.left: dots.right
        anchors.leftMargin: Theme.spaceSm
        anchors.verticalCenter: parent.verticalCenter
        text: root.label
        color: Theme.colorTextDim
        font.pixelSize: Theme.fontSmall
    }
}
