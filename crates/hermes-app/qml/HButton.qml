// Themed Button (Q2 control set). Built on the UNSTYLED QtQuick.Templates
// base so no stock Basic/Fusion chrome leaks through; every colour, border
// and font comes from the Theme singleton (Omarchy control-state tokens).
//   flat:       no chrome at rest (toolbar / dialog-footer buttons)
//   primary:    accent-filled call to action
//   highlighted: the selected/current state (config category tabs)
import QtQuick
import QtQuick.Templates as T

import click.mmb2.hermarchy 1.0

T.Button {
    id: control

    property bool primary: false

    hoverEnabled: true
    font.family: Theme.fontFamily
    font.pixelSize: Theme.fontDefault
    padding: Theme.spaceSm
    leftPadding: Theme.spaceMd
    rightPadding: Theme.spaceMd
    // Qt 6.11 templates report a zero implicit height for a Text content item
    // (observed: a 20px label inside a 0px button), so size from the content.
    implicitWidth: contentItem.implicitWidth + leftPadding + rightPadding
    implicitHeight: contentItem.implicitHeight + topPadding + bottomPadding

    contentItem: Text {
        text: control.text
        font.family: Theme.fontFamily
        font.pixelSize: Theme.fontDefault
        color: !control.enabled ? Theme.colorTextDim
               : control.primary ? Theme.colorTextOnAccent
               : Theme.colorText
        horizontalAlignment: Text.AlignHCenter
        verticalAlignment: Text.AlignVCenter
        elide: Text.ElideRight
    }

    background: Rectangle {
        radius: Theme.radiusSm
        color: control.primary ? Theme.colorAccent
               : control.down ? Theme.colorControlPressedFill
               : control.highlighted ? Theme.colorControlSelectedFill
               : control.hovered ? Theme.colorControlHoverFill
               : control.flat ? "transparent"
               : Theme.colorControlFill
        border.width: control.flat && !control.activeFocus ? 0 : Theme.borderWidth
        border.color: control.activeFocus ? Theme.colorControlFocusBorder
                      : control.primary ? Theme.colorAccent
                      : control.hovered ? Theme.colorControlHoverBorder
                      : Theme.colorControlBorder
    }
}
