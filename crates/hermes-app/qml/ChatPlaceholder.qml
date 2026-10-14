// Card T6 chat placeholder: the chat screen until card T8 lands the
// streaming UI. Renders nothing from the App bridge — the shell is the
// only live piece here (rail nav, ? palette, Ctrl+L bumps the observable
// shell.composerFocusSeq; the composer itself arrives with T8).
import QtQuick
import QtQuick.Controls

import com.m57.rustyhermes 1.0

Item {
    Column {
        anchors.centerIn: parent
        spacing: Theme.spaceSm

        Label {
            anchors.horizontalCenter: parent.horizontalCenter
            text: qsTr("Chat")
            font.pixelSize: Theme.fontHeading
            font.bold: true
            color: Theme.colorText
        }
        Label {
            anchors.horizontalCenter: parent.horizontalCenter
            text: qsTr("Streaming chat arrives with card T8 — the shell, shortcuts and ? palette are live.")
            color: Theme.colorTextDim
            font.pixelSize: Theme.fontSmall
            horizontalAlignment: Text.AlignHCenter
        }
    }
}