// Themed Dialog (Q2 control set): HPopup chrome, a title in the popup text
// colour, and a footer whose buttons are HButton (standardButtons supported).
import QtQuick
import QtQuick.Templates as T

import click.mmb2.hermarchy 1.0

T.Dialog {
    id: control

    padding: Theme.spaceMd
    font.family: Theme.fontFamily
    font.pixelSize: Theme.fontDefault

    T.Overlay.modal: Rectangle {
        color: Theme.colorScrim
    }

    background: Rectangle {
        color: Theme.colorPopupBackground
        radius: Theme.radiusSm
        border.width: Theme.borderWidth
        border.color: Theme.colorPopupBorder
    }

    header: Text {
        visible: control.title !== ""
        text: control.title
        font.family: Theme.fontFamily
        font.pixelSize: Theme.fontTitle
        color: Theme.colorPopupText
        bottomPadding: Theme.spaceSm
        elide: Text.ElideRight
    }

    footer: T.DialogButtonBox {
        standardButtons: control.standardButtons
        visible: count > 0
        spacing: Theme.spaceSm
        padding: Theme.spaceSm

        delegate: HButton {}
    }
}
