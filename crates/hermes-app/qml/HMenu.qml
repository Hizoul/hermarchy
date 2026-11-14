// Themed Menu (Q2 control set): menu surface + border from the Omarchy
// [menu] tokens; rows are HMenuItem.
import QtQuick
import QtQuick.Templates as T

import click.mmb2.hermarchy 1.0

T.Menu {
    id: control

    padding: Theme.borderWidth
    font.family: Theme.fontFamily
    font.pixelSize: Theme.fontDefault

    delegate: HMenuItem {}

    background: Rectangle {
        color: Theme.colorMenuBackground
        radius: Theme.radiusSm
        border.width: Theme.borderWidth
        border.color: Theme.colorMenuBorder
    }
}
