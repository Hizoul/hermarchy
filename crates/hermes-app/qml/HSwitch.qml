// Themed Switch (Q2 control set): flat track, square handle, accent when on.
import QtQuick
import QtQuick.Templates as T

import click.mmb2.hermarchy 1.0

T.Switch {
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
        width: Theme.spaceLg * 2
        height: Theme.spaceLg
        radius: Theme.radiusSm
        color: control.checked ? Theme.colorAccent : Theme.colorControlFill
        border.width: Theme.borderWidth
        border.color: control.activeFocus ? Theme.colorControlFocusBorder
                      : control.hovered ? Theme.colorControlHoverBorder
                      : Theme.colorControlBorder

        Rectangle {
            x: control.checked ? parent.width - width - Theme.borderWidth * 3 : Theme.borderWidth * 3
            y: Theme.borderWidth * 3
            width: parent.height - Theme.borderWidth * 6
            height: width
            radius: Theme.radiusSm
            color: control.checked ? Theme.colorTextOnAccent : Theme.colorTextDim
        }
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
