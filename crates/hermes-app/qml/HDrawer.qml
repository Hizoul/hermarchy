// Themed Drawer (Q2 control set): popup surface, scrim behind a modal drawer.
import QtQuick
import QtQuick.Templates as T

import click.mmb2.hermarchy 1.0

T.Drawer {
    id: control

    padding: Theme.spaceMd
    font.family: Theme.fontFamily
    font.pixelSize: Theme.fontDefault

    background: Rectangle {
        color: Theme.colorPopupBackground
        border.width: Theme.borderWidth
        border.color: Theme.colorPopupBorder
    }
}
