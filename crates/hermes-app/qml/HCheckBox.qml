// Themed CheckBox (Q2 control set): square indicator, accent fill when checked.
import QtQuick
import QtQuick.Templates as T

import click.mmb2.hermarchy 1.0

T.CheckBox {
    id: control

    hoverEnabled: true
    spacing: Theme.spaceSm
    implicitHeight: Math.max(indicator.height, contentItem.implicitHeight) + topPadding + bottomPadding
    implicitWidth: indicator.width + spacing + contentItem.implicitWidth + leftPadding + rightPadding
    font.family: Theme.fontFamily
    font.pixelSize: Theme.fontDefault

    indicator: Rectangle {
        x: control.leftPadding
        y: control.topPadding + (control.availableHeight - height) / 2
        width: Theme.spaceLg
        height: Theme.spaceLg
        radius: Theme.radiusSm
        color: control.checked ? Theme.colorAccent
               : control.hovered ? Theme.colorControlHoverFill
               : Theme.colorControlFill
        border.width: Theme.borderWidth
        border.color: control.activeFocus ? Theme.colorControlFocusBorder
                      : control.hovered ? Theme.colorControlHoverBorder
                      : Theme.colorControlBorder
    }

    contentItem: Text {
        leftPadding: control.indicator.width + control.spacing
        text: control.text
        font: control.font
        color: control.enabled ? Theme.colorText : Theme.colorTextDim
        verticalAlignment: Text.AlignVCenter
        elide: Text.ElideRight
    }
}
