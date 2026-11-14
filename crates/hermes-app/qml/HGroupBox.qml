// Themed GroupBox (Q2 control set): flat surface frame, 1px border, the
// title in the dim text colour.
import QtQuick
import QtQuick.Templates as T

import click.mmb2.hermarchy 1.0

T.GroupBox {
    id: control

    padding: Theme.spaceSm
    font.family: Theme.fontFamily
    font.pixelSize: Theme.fontSmall

    label: Text {
        x: control.leftPadding
        width: control.availableWidth
        text: control.title
        font: control.font
        color: Theme.colorTextDim
        elide: Text.ElideRight
    }

    background: Rectangle {
        anchors.fill: parent
        anchors.topMargin: control.label.visible ? control.label.height / 2 : 0
        radius: Theme.radiusSm
        color: "transparent"
        border.width: Theme.borderWidth
        border.color: Theme.colorControlBorder
    }
}
