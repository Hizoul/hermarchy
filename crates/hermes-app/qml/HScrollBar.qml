// Themed ScrollBar (Q2 control set): thin, square, colorBorder handle; it
// reads fully when active (hover / drag / scrolling) and stays faint otherwise.
import QtQuick
import QtQuick.Templates as T

import click.mmb2.hermarchy 1.0

T.ScrollBar {
    id: control

    contentItem: Rectangle {
        implicitWidth: Theme.spaceSm
        implicitHeight: Theme.spaceSm
        radius: Theme.radiusSm
        color: Theme.colorBorder
        opacity: control.pressed || control.hovered ? 1.0 : control.active ? 0.7 : 0.35
    }
}
