// Themed ComboBox (Q2 control set): field chrome like HTextField, a
// popup list on the menu surface tokens, selected row in the menu selection.
import QtQuick
import QtQuick.Templates as T

import click.mmb2.hermarchy 1.0

T.ComboBox {
    id: control

    hoverEnabled: true
    font.family: Theme.fontFamily
    font.pixelSize: Theme.fontDefault
    padding: Theme.spaceSm
    leftPadding: Theme.spaceSm
    rightPadding: Theme.spaceMd
    implicitHeight: contentItem.implicitHeight + topPadding + bottomPadding

    contentItem: Text {
        text: control.displayText
        font: control.font
        color: control.enabled ? Theme.colorText : Theme.colorTextDim
        verticalAlignment: Text.AlignVCenter
        elide: Text.ElideRight
    }

    indicator: Text {
        x: control.width - width - control.rightPadding / 2
        y: control.topPadding + (control.availableHeight - height) / 2
        text: "\u25BE"
        font: control.font
        color: control.enabled ? Theme.colorTextDim : Theme.colorControlBorder
    }

    background: Rectangle {
        radius: Theme.radiusSm
        color: control.hovered ? Theme.colorControlHoverFill : Theme.colorControlFill
        border.width: Theme.borderWidth
        border.color: control.activeFocus || control.popup.visible ? Theme.colorControlFocusBorder
                      : control.hovered ? Theme.colorControlHoverBorder
                      : Theme.colorControlBorder
    }

    delegate: T.ItemDelegate {
        id: row
        required property int index

        width: ListView.view ? ListView.view.width : control.width
        highlighted: control.highlightedIndex === index
        hoverEnabled: true
        font.family: Theme.fontFamily
        font.pixelSize: Theme.fontDefault
        padding: Theme.spaceSm
        leftPadding: Theme.spaceSm

        contentItem: Text {
            text: control.textAt(row.index)
            font: row.font
            color: row.highlighted ? Theme.colorMenuSelectedText : Theme.colorMenuText
            verticalAlignment: Text.AlignVCenter
            elide: Text.ElideRight
        }

        background: Rectangle {
            color: row.highlighted ? Theme.colorMenuSelectedBackground : "transparent"
        }
    }

    popup: T.Popup {
        y: control.height
        width: control.width
        implicitHeight: list.contentHeight
        padding: Theme.borderWidth

        background: Rectangle {
            color: Theme.colorPopupBackground
            border.width: Theme.borderWidth
            border.color: Theme.colorPopupBorder
            radius: Theme.radiusSm
        }

        contentItem: ListView {
            SmoothWheelHandler { flickable: list }
            id: list
            clip: true
            implicitHeight: contentHeight
            model: control.delegateModel
            currentIndex: control.highlightedIndex
        }
    }
}
