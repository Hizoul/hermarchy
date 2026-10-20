// Port of mobile `ui/common/StateViews.kt` EmptyState semantics: title,
// optional subtitle, optional action. No color literals.
import QtQuick
import QtQuick.Controls

Item {
    id: root

    property string title: ""
    property string subtitle: ""
    property string actionLabel: ""
    property bool showAction: false

    signal action()

    implicitWidth: 300
    implicitHeight: 220

    Column {
        anchors.centerIn: parent
        spacing: 10

        Label {
            anchors.horizontalCenter: parent.horizontalCenter
            text: root.title
            font.bold: true
            font.pixelSize: 18
            horizontalAlignment: Text.AlignHCenter
        }

        Label {
            anchors.horizontalCenter: parent.horizontalCenter
            visible: root.subtitle !== ""
            text: root.subtitle
            opacity: 0.85
            wrapMode: Text.Wrap
            horizontalAlignment: Text.AlignHCenter
        }

        HButton {
            anchors.horizontalCenter: parent.horizontalCenter
            visible: root.showAction && root.actionLabel !== ""
            text: root.actionLabel
            onClicked: root.action()
        }
    }
}