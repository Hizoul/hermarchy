// Themed MenuItem (Q2 control set): the highlighted row uses the Omarchy
// [menu] selected-background / selected-text tokens.
import QtQuick
import QtQuick.Templates as T

import click.mmb2.hermarchy 1.0

T.MenuItem {
    id: control

    hoverEnabled: true
    font.family: Theme.fontFamily
    font.pixelSize: Theme.fontDefault
    padding: Theme.spaceSm
    leftPadding: Theme.spaceMd
    rightPadding: Theme.spaceMd
    implicitWidth: contentItem.implicitWidth + leftPadding + rightPadding
    implicitHeight: contentItem.implicitHeight + topPadding + bottomPadding

    contentItem: Text {
        text: control.text
        font: control.font
        color: !control.enabled ? Theme.colorTextDim
               : control.highlighted ? Theme.colorMenuSelectedText
               : Theme.colorMenuText
        verticalAlignment: Text.AlignVCenter
        elide: Text.ElideRight
    }

    background: Rectangle {
        color: control.highlighted ? Theme.colorMenuSelectedBackground : "transparent"
    }
}
