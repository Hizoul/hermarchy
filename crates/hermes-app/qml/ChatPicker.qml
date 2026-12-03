// Q23 model and reasoning picker: the panel above the composer that the
// composer pill opens (Alt+M for the model, Alt+R for the reasoning level,
// /model and /reasoning typed alone). The rows come from the Chat bridge
// (modelPickerRows, reasoningLevelsJson); this file keeps the selection and
// the panel's visibility, and runs the registry commands the chat screen
// routes here (chat.picker_up / _down / _commit / _cancel). Up and Down move,
// Enter chooses, Esc closes. Tab moves on like any other control, and the
// panel closes when focus leaves it. Colors, fonts and spacing are Theme tokens.
import QtQuick

import click.mmb2.hermarchy 1.0

Rectangle {
    id: panel

    // The Chat bridge: the rows and the choice calls.
    property var chat: null
    // The shell: the picker's own keys go through its registry.
    property var shell: null
    // "" (closed), "model" or "reasoning".
    property string kind: ""
    readonly property bool open: kind !== ""
    // Emitted when the panel closes. `refocus` is true for a choice or Esc
    // (the keyboard goes back to the composer); false when focus left.
    signal closed(bool refocus)

    // The selected row and the rows the bridge returned for the filter.
    property int index: 0
    property var items: []

    // Measures one row's text line for the list's row height.
    TextMetrics {
        id: rowProbe
        font.family: Theme.fontMonoFamily
        font.pixelSize: Theme.fontDefault
        text: "Ag"
    }

    visible: open
    implicitHeight: open ? column.implicitHeight + 2 * Theme.spaceXs : 0
    color: Theme.colorSurface
    border.width: Theme.borderWidth
    border.color: Theme.colorBorder
    radius: Theme.radiusSm
    clip: true

    // Open the picker of `which` ("model" or "reasoning") and take the keys.
    function show(which) {
        kind = which
        search.text = ""
        index = 0
        reload()
        // The model picker opens on the row the header names (the pending pick,
        // else the configured default); the reasoning picker opens on the first row.
        if (which === "model") {
            for (let i = 0; i < items.length; ++i) {
                if (items[i].current === true) {
                    index = i
                    break
                }
            }
        }
        if (which === "model")
            search.forceActiveFocus()
        else
            keys.forceActiveFocus()
    }

    // Re-read the rows (the filter changed, or the catalog arrived).
    function reload() {
        if (!open || !chat) {
            items = []
            return
        }
        items = JSON.parse(kind === "model" ? chat.modelPickerRows(search.text)
                                            : chat.reasoningLevelsJson())
        if (index >= items.length)
            index = Math.max(0, items.length - 1)
    }

    function close(refocus) {
        if (!open)
            return
        kind = ""
        items = []
        index = 0
        closed(refocus)
    }

    // Choose the selected row: a model switch or a reasoning write, then close.
    function commit() {
        if (!open || items.length === 0)
            return
        const row = items[index]
        if (kind === "model")
            chat.setSessionModel(row.provider, row.model)
        else
            chat.setReasoning(row.level)
        close(true)
    }

    // The registry commands the chat screen routes here. Returns true when
    // the command was the picker's (the caller stops routing it).
    function command(name) {
        if (!open)
            return false
        switch (name) {
        case "chat.picker_up":
            if (items.length > 0)
                index = (index + items.length - 1) % items.length
            return true
        case "chat.picker_down":
            if (items.length > 0)
                index = (index + 1) % items.length
            return true
        case "chat.picker_commit":
            commit()
            return true
        case "chat.picker_cancel":
            close(true)
            return true
        }
        return false
    }

    // The filter field and the list forward the picker's keys to the
    // registry, so they reach the picker whichever of them holds focus.
    function forward(event) {
        const k = event.key
        if (k !== Qt.Key_Up && k !== Qt.Key_Down && k !== Qt.Key_Return
                && k !== Qt.Key_Enter && k !== Qt.Key_Escape)
            return
        if (shell && shell.handleKey(k, event.modifiers, event.text))
            event.accepted = true
    }

    // Focus that leaves the panel closes it, so the registry's picker keys
    // never act on a control the user has moved away from. The scope holds
    // every control in the panel, so focus moving between them keeps it open.
    FocusScope {
        id: scope
        anchors.fill: parent
        onActiveFocusChanged: {
            if (!activeFocus && panel.open)
                panel.close(false)
        }

    Column {
        id: column
        x: Theme.spaceXs
        y: Theme.spaceXs
        width: panel.width - 2 * Theme.spaceXs
        spacing: Theme.spaceXs

        Text {
            id: title
            leftPadding: Theme.spaceSm
            text: panel.kind === "model" ? qsTr("Model") : qsTr("Reasoning")
            font.family: Theme.fontFamily
            font.pixelSize: Theme.fontDefault
            font.bold: true
            color: Theme.colorText
        }

        HTextField {
            id: search
            visible: panel.kind === "model"
            width: column.width
            placeholderText: qsTr("Filter by provider or model")
            activeFocusOnTab: true
            onTextEdited: {
                panel.index = 0
                panel.reload()
            }
            Keys.onPressed: (event) => panel.forward(event)
        }

        // Reasoning has no filter field; this item takes the keys instead.
        Item {
            id: keys
            width: column.width
            height: 0
            visible: panel.kind === "reasoning"
            activeFocusOnTab: true
            Keys.onPressed: (event) => panel.forward(event)
        }

        Text {
            id: empty
            visible: panel.items.length === 0
            leftPadding: Theme.spaceSm
            width: column.width
            wrapMode: Text.WordWrap
            text: panel.kind === "model"
                  ? qsTr("No models match.")
                  : (panel.chat && panel.chat.reasoningHint.length > 0
                     ? panel.chat.reasoningHint
                     : qsTr("No reasoning levels for this model."))
            font.pixelSize: Theme.fontSmall
            color: Theme.colorTextDim
        }

        ListView {
            SmoothWheelHandler { flickable: list }
            id: list
            width: column.width
            height: Math.min(contentHeight, 10 * rowHeight)
            visible: panel.items.length > 0
            clip: true
            interactive: false
            model: panel.items
            currentIndex: panel.index
            // One row: the text line plus the padding (the delegate's Row sizes
            // from the same font, so the rows line up with the probe).
            readonly property int rowHeight: rowProbe.height + 2 * Theme.spaceXs

            onCurrentIndexChanged: positionViewAtIndex(currentIndex, ListView.Contain)

            delegate: Rectangle {
                id: row
                required property int index
                required property var modelData

                readonly property bool selected: index === panel.index
                readonly property string primary: panel.kind === "model" ? modelData.model : modelData.label
                readonly property string secondary: panel.kind === "model"
                    ? modelData.provider_name + (modelData.cues ? "  ·  " + modelData.cues : "")
                    : modelData.level

                width: list.width
                height: list.rowHeight
                color: selected ? Theme.colorSurfaceSelected : Theme.colorSurface
                radius: Theme.radiusSm

                Row {
                    id: rowLine
                    anchors.verticalCenter: parent.verticalCenter
                    x: Theme.spaceSm
                    width: row.width - 2 * Theme.spaceSm
                    spacing: Theme.spaceSm

                    Text {
                        id: primaryText
                        text: row.primary
                        font.family: Theme.fontMonoFamily
                        font.pixelSize: Theme.fontDefault
                        font.bold: row.selected
                        color: row.selected ? Theme.colorAccent : Theme.colorText
                    }
                    Text {
                        width: Math.max(0, rowLine.width - primaryText.implicitWidth - rowLine.spacing)
                        text: row.secondary
                        elide: Text.ElideRight
                        font.pixelSize: Theme.fontSmall
                        color: Theme.colorTextDim
                    }
                }

                MouseArea {
                    anchors.fill: parent
                    onClicked: {
                        panel.index = row.index
                        panel.commit()
                    }
                }
            }
        }

        Text {
            width: column.width
            leftPadding: Theme.spaceSm
            topPadding: Theme.spaceXs
            wrapMode: Text.WordWrap
            text: panel.kind === "model"
                  ? qsTr("Type to filter · Up/Down move · Enter chooses · Esc closes")
                  : qsTr("Up/Down move · Enter chooses · Esc closes")
            font.pixelSize: Theme.fontSmall
            color: Theme.colorTextDim
            elide: Text.ElideRight
        }
    }
}
}
