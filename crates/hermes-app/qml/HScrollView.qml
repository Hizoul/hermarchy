// Themed ScrollView (Q2 control set): the stock ScrollView draws stock
// scrollbars, so every scroll area gets HScrollBar on both axes.
import QtQuick
import QtQuick.Templates as T

import click.mmb2.hermarchy 1.0

T.ScrollView {
    id: control

    T.ScrollBar.vertical: HScrollBar {}
    T.ScrollBar.horizontal: HScrollBar {}
}
