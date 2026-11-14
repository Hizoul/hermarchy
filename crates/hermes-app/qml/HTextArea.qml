// Themed TextArea (Q2 control set): same chrome as HTextField.
import QtQuick
import QtQuick.Templates as T

import click.mmb2.hermarchy 1.0

T.TextArea {
    id: control

    hoverEnabled: true
    selectByMouse: true
    font.family: Theme.fontMonoFamily
    font.pixelSize: Theme.fontDefault
    color: enabled ? Theme.colorText : Theme.colorTextDim
    placeholderTextColor: Theme.colorTextDim
    selectionColor: Theme.colorSelection
    selectedTextColor: Theme.colorText
    padding: Theme.spaceSm
    // Templates report a zero implicit height for fields (same as HButton);
    // size from the text metrics so an empty field keeps its frame.
    implicitHeight: contentHeight + topPadding + bottomPadding
    background: Rectangle {
        radius: Theme.radiusSm
        color: control.hovered ? Theme.colorControlHoverFill : Theme.colorControlFill
        border.width: Theme.borderWidth
        border.color: control.activeFocus ? Theme.colorControlFocusBorder
                      : control.hovered ? Theme.colorControlHoverBorder
                      : Theme.colorControlBorder
    }

    // Placeholder over the empty area (the templates leave drawing it to the
    // style; see HTextField).
    Text {
        x: control.leftPadding
        y: control.topPadding
        width: control.availableWidth
        height: control.availableHeight
        text: control.placeholderText
        font: control.font
        color: control.placeholderTextColor
        wrapMode: Text.Wrap
        visible: !control.length && !control.preeditText
    }
}
