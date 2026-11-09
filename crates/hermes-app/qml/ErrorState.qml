// Port of mobile `ui/common/StateViews.kt` ErrorState semantics: a centered
// message with an optional retry action (mobile's copy-to-clipboard helper is
// a desktop delta — dropped for the T7 MVP). No color literals.
import QtQuick
import QtQuick.Controls

Item {
    id: root

    property string message: ""
    property bool showRetry: true
    // Optional second action (empty = hidden), e.g. "New conversation".
    property string actionText: ""

    signal retry()
    signal action()

    implicitWidth: 280
    implicitHeight: 160

    Column {
        anchors.centerIn: parent
        spacing: 12

        Label {
            anchors.horizontalCenter: parent.horizontalCenter
            text: root.message
            wrapMode: Text.Wrap
            horizontalAlignment: Text.AlignHCenter
        }

        HButton {
            visible: root.showRetry
            anchors.horizontalCenter: parent.horizontalCenter
            text: qsTr("Retry")
            onClicked: root.retry()
        }

        HButton {
            visible: root.actionText.length > 0
            anchors.horizontalCenter: parent.horizontalCenter
            text: root.actionText
            onClicked: root.action()
        }
    }
}