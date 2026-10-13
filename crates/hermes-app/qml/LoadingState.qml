// Port of mobile `ui/common/StateViews.kt` LoadingState semantics: a centered
// spinner with an optional subtitle. Theme note: no color literals — the
// default platform palette styles everything until card T10 lands theme
// tokens (AGENTS.md / mobile issue #622 parity).
import QtQuick
import QtQuick.Controls

Item {
    id: root

    property string subtitle: ""

    implicitWidth: 240
    implicitHeight: 160

    Column {
        anchors.centerIn: parent
        spacing: 12

        BusyIndicator {
            anchors.horizontalCenter: parent.horizontalCenter
            running: root.visible
        }

        Label {
            visible: root.subtitle !== ""
            text: root.subtitle
            opacity: 0.85
            horizontalAlignment: Text.AlignHCenter
        }
    }
}