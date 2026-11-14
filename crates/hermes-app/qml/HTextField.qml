// Themed TextField (Q2 control set): filled field, 1px border, accent focus
// ring, selectable text. Built on the unstyled QtQuick.Templates base.
import QtQuick
import QtQuick.Templates as T

import click.mmb2.hermarchy 1.0

T.TextField {
    id: control

    hoverEnabled: true
    selectByMouse: true
    font.family: Theme.fontFamily
    font.pixelSize: Theme.fontDefault
    color: enabled ? Theme.colorText : Theme.colorTextDim
    placeholderTextColor: Theme.colorTextDim
    selectionColor: Theme.colorSelection
    selectedTextColor: Theme.colorText
    padding: Theme.spaceSm
    // Templates report a zero implicit height for fields (same as HButton);
    // size from the text metrics so an empty field keeps its frame.
    implicitHeight: contentHeight + topPadding + bottomPadding
    leftPadding: Theme.spaceSm
    rightPadding: Theme.spaceSm

    background: Rectangle {
        radius: Theme.radiusSm
        color: control.hovered ? Theme.colorControlHoverFill : Theme.colorControlFill
        border.width: Theme.borderWidth
        border.color: control.activeFocus ? Theme.colorControlFocusBorder
                      : control.hovered ? Theme.colorControlHoverBorder
                      : Theme.colorControlBorder
    }

    // The placeholder is drawn by the style in stock Qt; the templates leave it
    // to us, so it is a plain Text over the empty field.
    Text {
        x: control.leftPadding
        y: control.topPadding
        width: control.availableWidth
        height: control.availableHeight
        text: control.placeholderText
        font: control.font
        color: control.placeholderTextColor
        verticalAlignment: Text.AlignVCenter
        elide: Text.ElideRight
        visible: !control.length && !control.preeditText
    }
}
