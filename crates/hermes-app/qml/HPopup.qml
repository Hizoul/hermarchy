// Themed Popup (Q2 control set): popup surface + 1px border, no drop shadow.
// Modal popups dim the window with the scrim token.
import QtQuick
import QtQuick.Templates as T

import click.mmb2.hermarchy 1.0

T.Popup {
    id: control

    padding: Theme.spaceMd
    font.family: Theme.fontFamily
    font.pixelSize: Theme.fontDefault

    T.Overlay.modal: Rectangle {
        color: Theme.colorScrim
    }
    T.Overlay.modeless: Rectangle {
        color: "transparent"
    }

    background: Rectangle {
        color: Theme.colorPopupBackground
        radius: Theme.radiusSm
        border.width: Theme.borderWidth
        border.color: Theme.colorPopupBorder
    }
}
