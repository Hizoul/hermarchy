// Card Q11 slash-command autocomplete: the palette-look popup above the
// chat composer. The rows come from the Rust `slash` module through
// chat.slashSuggest(text); this file keeps only the selection and the
// popup's visibility, and runs the registry commands the chat screen routes
// here (chat.slash_next / _prev / _accept / _close). Colors, fonts and
// spacing are Theme tokens (no literals).
//
// Enter completes a partial name and sends an exact one; Tab always
// completes; Esc dismisses the popup for the current text.
import QtQuick

import click.mmb2.hermarchy 1.0

Rectangle {
    id: popup

    // The Chat bridge (rows come from its slashSuggest).
    property var chat: null
    // The composer text the rows are computed for.
    property string text: ""
    // The composer holds keyboard focus (the popup only opens while typing).
    property bool active: false

    // Emitted with the composer text to set (the name plus a space).
    signal completed(string text)
    // Emitted when Enter sends an exact command name (no completion needed).
    signal submitRequested()

    // Text the popup was dismissed for (Esc). Typing changes the text, which
    // reopens the popup.
    property string dismissedFor: ""
    property int index: 0

    readonly property var items: chat ? JSON.parse(chat.slashSuggest(text)) : []
    readonly property bool open: active && items.length > 0 && text !== dismissedFor

    visible: open
    implicitHeight: open ? column.implicitHeight + 2 * Theme.spaceXs : 0
    color: Theme.colorSurface
    border.width: Theme.borderWidth
    border.color: Theme.colorBorder
    radius: Theme.radiusSm
    clip: true

    onTextChanged: index = 0

    // Registry commands routed by the chat screen. Returns true when the
    // command was the popup's (the caller then stops routing it).
    function command(name) {
        if (!open)
            return false
        switch (name) {
        case "chat.slash_next":
            index = (index + 1) % items.length
            return true
        case "chat.slash_prev":
            index = (index + items.length - 1) % items.length
            return true
        case "chat.slash_accept":
            accept()
            return true
        case "chat.slash_close":
            dismissedFor = text
            return true
        }
        return false
    }

    // Tab or Enter on the selected row: an exact name sends, a partial one
    // completes to "/name ".
    function accept() {
        const name = items[index].name
        if (text.trim() === name)
            submitRequested()
        else
            completed(name + " ")
    }

    Column {
        id: column
        x: Theme.spaceXs
        y: Theme.spaceXs
        width: popup.width - 2 * Theme.spaceXs
        spacing: 0

        Repeater {
            model: popup.items.length
            delegate: Rectangle {
                id: row
                required property int index

                readonly property var entry: popup.items[index]
                readonly property bool selected: index === popup.index

                width: column.width
                height: rowLine.implicitHeight + 2 * Theme.spaceXs
                color: selected ? Theme.colorSurfaceSelected : Theme.colorSurface
                radius: Theme.radiusSm

                Row {
                    id: rowLine
                    anchors.verticalCenter: parent.verticalCenter
                    x: Theme.spaceSm
                    width: row.width - 2 * Theme.spaceSm
                    spacing: Theme.spaceSm

                    Text {
                        id: nameText
                        text: row.entry.name
                        font.family: Theme.fontMonoFamily
                        font.pixelSize: Theme.fontDefault
                        font.bold: row.selected
                        color: row.selected ? Theme.colorAccent : Theme.colorText
                    }
                    Text {
                        id: argsText
                        visible: row.entry.args.length > 0
                        text: row.entry.args
                        font.family: Theme.fontMonoFamily
                        font.pixelSize: Theme.fontSmall
                        color: Theme.colorTextDim
                    }
                    Text {
                        width: Math.max(0, rowLine.width - nameText.implicitWidth
                                        - (row.entry.args.length > 0 ? argsText.implicitWidth + rowLine.spacing : 0))
                        text: row.entry.desc
                        elide: Text.ElideRight
                        font.pixelSize: Theme.fontSmall
                        color: Theme.colorTextDim
                    }
                }

                MouseArea {
                    anchors.fill: parent
                    onClicked: {
                        popup.index = row.index
                        popup.accept()
                    }
                }
            }
        }

        Text {
            width: column.width
            leftPadding: Theme.spaceSm
            topPadding: Theme.spaceXs
            text: qsTr("Tab completes · Enter sends an exact name · Esc closes")
            font.pixelSize: Theme.fontSmall
            color: Theme.colorTextDim
            elide: Text.ElideRight
        }
    }
}
