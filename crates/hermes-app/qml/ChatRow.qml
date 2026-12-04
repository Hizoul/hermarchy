// Card Q5 transcript row: one message as a flat rusty-bui block. ONE row
// component renders all four roles (user / agent / tool / system) through a
// Loader over the inline Components below, so every role reads the same
// parallel bridge arrays (chat.rowKinds / rowTexts / rowRaws / rowTimes /
// rowReasonings / rowCodeBlocks / rowStatuses) at `index`. Logic stays in
// Rust; this file only lays out, binds and forwards commands to the
// transcript (`transcript`), which owns the clipboard, the menu and scrolling.
//
// Selection: every text body is a read-only TextEdit with selectByMouse, so
// a mouse drag selects text (the transcript Flickable is not drag-scrollable).
import QtQuick
import QtQuick.Controls

import click.mmb2.hermarchy 1.0

Item {
    id: row

    required property int index
    required property var chat
    // The owning ChatTranscript (clipboard, context menu, command surface).
    required property var transcript

    readonly property string kind: chat.rowKinds[index]
    // Stable row id: keys the transcript's per-block open state (card t_01bee4c7).
    readonly property string rowId: chat.rowIds[index]
    readonly property string rowStatus: chat.rowStatuses[index]
    readonly property string plainText: chat.rowTexts[index]
    readonly property string raw: chat.rowRaws[index]
    readonly property string reasoning: chat.rowReasonings[index]
    // Tool rows: the command, or the live tail while the call runs.
    readonly property string detail: chat.rowDetails[index]
    // Non-shell tool rows: the finished result text, shown while expanded.
    readonly property string result: chat.rowResults[index] || ""
    // Shell tool rows (card t_3db6ec4f): the command block Rust built, as
    // {cmds:[{m,t,x}], out:[{e,t}], exit, more, live}; null for other rows.
    readonly property var terminal: (chat.rowTerminals[index] || "") !== ""
        ? JSON.parse(chat.rowTerminals[index]) : null
    // mobile #459: host image of a tool result ("" = none; tool rows only).
    readonly property string imagePath: chat.rowImagePaths[index] || ""
    readonly property var codeBlocks: JSON.parse(chat.rowCodeBlocks[index] || "[]")
    // mobile #1696: resolved MEDIA: files of an agent row ([{url,name,image}]).
    readonly property var mediaItems: JSON.parse(chat.rowMedia[index] || "[]")
    readonly property string stamp: {
        var ms = parseInt(chat.rowTimes[index], 10)
        return ms > 0 ? Qt.formatTime(new Date(ms), "HH:mm") : ""
    }

    // The main body TextEdit of the current variant (tests + the context
    // menu reach the selectable text through this).
    function bodyEdit() {
        return body.item && body.item.edit ? body.item.edit : null
    }
    // The agent row's hover Copy button (null for other roles); the smoke
    // reads its geometry to prove hover never reflows the message.
    function copyButton() {
        return body.item && body.item.copyButton ? body.item.copyButton : null
    }
    // Tool rows: the header's "raw" toggle (null for other roles).
    function rawToggle() {
        return body.item && body.item.rawToggle ? body.item.rawToggle : null
    }
    // Tool rows: the result text item (null for other roles).
    function resultItem() {
        return body.item && body.item.resultItem ? body.item.resultItem : null
    }

    // Links: Qt's rich text paints anchors in its built-in blue, unreadable on
    // dark themes, and TextEdit has no linkColor. The theme's link token goes
    // inline on each anchor (computed from the token; no literals here).
    function cssColor(c) {
        function hex(v) {
            var s = Math.round(v * 255).toString(16)
            return s.length < 2 ? "0" + s : s
        }
        return "#" + hex(c.r) + hex(c.g) + hex(c.b)
    }
    // Code blocks: RichText <pre> has no background, so each block is
    // wrapped in a one-cell table with the surface-alt fill and a 1px border
    // (flat Omarchy shape; the <pre> keeps the monospace default).
    function linked(html) {
        var codeOpen = "<table width=\"100%\" cellpadding=\"6\" cellspacing=\"0\" border=\"1\""
            + " bordercolor=\"" + cssColor(Theme.colorBorder) + "\""
            + " bgcolor=\"" + cssColor(Theme.colorSurfaceAlt) + "\"><tr><td><pre>"
        return html.replace(/<pre>/g, codeOpen)
            .replace(/<\/pre>/g, "</pre></td></tr></table>")
            .replace(/<a href=/g, "<a style=\"color:" + cssColor(Theme.colorLink) + "\" href=")
    }

    width: parent ? parent.width : 0
    height: body.item ? body.item.height : 0

    HoverHandler {
        id: hover
    }

    Loader {
        id: body
        width: row.width
        sourceComponent: row.kind === "user" ? userRow
                       : row.kind === "agent" ? agentRow
                       : row.kind === "tool" ? toolRow
                       : systemRow
    }

    // Card t_01bee4c7: the keyboard-focused message. Drawn with the focus-ring
    // token, and only while the transcript itself holds focus.
    Rectangle {
        anchors.fill: parent
        visible: row.transcript.flick.activeFocus && row.transcript.focusedId === row.rowId
        color: "transparent"
        border.width: Theme.borderWidth
        border.color: Theme.colorControlFocusBorder
        z: 5
    }

    // ── user: right-aligned bordered block, at most ~75% of the row ──
    Component {
        id: userRow
        Item {
            id: userRoot
            property alias edit: userEdit
            width: row.width
            height: userBox.height + stampLine.height + Theme.spaceXs

            Text {
                id: measure
                visible: false
                text: row.raw
                font.pixelSize: Theme.fontDefault
            }
            Rectangle {
                id: userBox
                anchors.right: parent.right
                width: Math.min(userRoot.width * 0.75,
                                measure.implicitWidth + 2 * Theme.spaceSm + Theme.borderWidth * 2)
                height: userEdit.height + 2 * Theme.spaceSm
                color: Theme.colorSurface
                border.width: Theme.borderWidth
                border.color: Theme.colorBorder

                TextEdit {
                    id: userEdit
                    x: Theme.spaceSm
                    y: Theme.spaceSm
                    width: userBox.width - 2 * Theme.spaceSm
                    height: contentHeight
                    readOnly: true
                    selectByMouse: true
                    activeFocusOnPress: false
                    textFormat: TextEdit.PlainText
                    wrapMode: TextEdit.Wrap
                    text: row.raw
                    color: Theme.colorText
                    selectionColor: Theme.colorSelection
                    selectedTextColor: Theme.colorTextOnAccent
                    font.pixelSize: Theme.fontDefault
                }
                MouseArea {
                    anchors.fill: parent
                    acceptedButtons: Qt.RightButton
                    onClicked: (mouse) => row.transcript.openMenu(userEdit, row.raw, mouse.x, mouse.y)
                }
            }
            Row {
                id: userTools
                anchors.right: userBox.left
                anchors.rightMargin: Theme.spaceSm
                anchors.bottom: userBox.bottom
                spacing: Theme.spaceXs
                visible: hover.hovered
                HButton {
                    text: qsTr("Copy")
                    activeFocusOnTab: true
                    onClicked: row.transcript.copyText(row.raw)
                }
            }
            Text {
                id: stampLine
                anchors.right: parent.right
                anchors.top: userBox.bottom
                anchors.topMargin: Theme.spaceXs
                // Failed dispatches say why the message is not a plain sent row.
                readonly property bool failedDelivery: row.rowStatus === "uncertain"
                    || row.rowStatus === "rejected"
                text: row.rowStatus === "uncertain" ? qsTr("Not confirmed: may already be queued")
                    : row.rowStatus === "rejected" ? qsTr("Not sent: chat open in another window")
                    : row.rowStatus === "queued" ? qsTr("Queued · sent when the turn ends")
                    : row.stamp
                visible: text.length > 0
                color: failedDelivery ? Theme.colorError : Theme.colorTextDim
                font.pixelSize: Theme.fontSmall
            }
        }
    }

    // ── agent: full width, no border; markdown (RichText) body ──
    Component {
        id: agentRow
        Column {
            id: agentRoot
            property alias edit: bodyText
            property alias copyButton: copyAgent
            width: row.width
            spacing: Theme.spaceXs

            // Collapsed "Thinking…" expander (state.reasoning, Q5 §6).
            Item {
                id: thinkingHead
                visible: row.reasoning.length > 0
                width: parent.width
                height: thinkingLabel.height
                // Block state lives in the transcript (Ctrl+O, Enter/Space, click).
                property bool open: row.transcript.blockOpen(row.rowId)

                Text {
                    id: thinkingLabel
                    text: (thinkingHead.open ? "▾ " : "▸ ") + qsTr("Thinking…")
                    color: Theme.colorTextDim
                    font.pixelSize: Theme.fontSmall
                }
                MouseArea {
                    anchors.fill: thinkingLabel
                    cursorShape: Qt.PointingHandCursor
                    onClicked: {
                        row.transcript.focusRow(row.index)
                        row.transcript.setBlockOpen(row.rowId, !thinkingHead.open)
                    }
                }
            }
            TextEdit {
                visible: thinkingHead.visible && thinkingHead.open
                width: parent.width
                height: contentHeight
                readOnly: true
                selectByMouse: true
                activeFocusOnPress: false
                textFormat: TextEdit.PlainText
                wrapMode: TextEdit.Wrap
                text: row.reasoning
                color: Theme.colorTextDim
                selectionColor: Theme.colorSelection
                selectedTextColor: Theme.colorTextOnAccent
                font.pixelSize: Theme.fontSmall
            }

            Item {
                width: parent.width
                height: bodyText.height

                TextEdit {
                    id: bodyText
                    width: parent.width
                    height: contentHeight
                    readOnly: true
                    selectByMouse: true
                    activeFocusOnPress: false
                    textFormat: TextEdit.RichText
                    wrapMode: TextEdit.Wrap
                    text: row.linked(row.plainText)
                    color: Theme.colorText
                    selectionColor: Theme.colorSelection
                    selectedTextColor: Theme.colorTextOnAccent
                    font.pixelSize: Theme.fontDefault
                    onLinkActivated: (link) => Qt.openUrlExternally(link)
                }
                // Right-click menu, and the hover link affordance: the
                // MouseArea accepts no drag buttons, so selection stays intact.
                MouseArea {
                    id: bodyHover
                    anchors.fill: parent
                    acceptedButtons: Qt.RightButton
                    hoverEnabled: true
                    property string linkUnder: ""
                    cursorShape: linkUnder.length > 0 ? Qt.PointingHandCursor : Qt.IBeamCursor
                    onPositionChanged: (mouse) => {
                        linkUnder = bodyText.linkAt(mouse.x, mouse.y)
                    }
                    onExited: linkUnder = ""
                    onClicked: (mouse) => row.transcript.openMenu(bodyText, row.raw, mouse.x, mouse.y)
                    ToolTip.visible: linkUnder.length > 0 && containsMouse
                    ToolTip.text: linkUnder
                    ToolTip.delay: 300
                }
            }

            // mobile #1696: MEDIA: files of this row. Images render inline at
            // the row width; every other file is a tappable chip that opens
            // its gateway URL in the browser (like mobile ACTION_VIEW).
            Repeater {
                model: row.mediaItems
                delegate: Item {
                    id: mediaItem
                    required property var modelData
                    width: agentRoot.width
                    height: modelData.image ? mediaImage.height : mediaChip.height

                    Image {
                        id: mediaImage
                        visible: mediaItem.modelData.image && status !== Image.Error
                        width: parent.width
                        height: status === Image.Ready && sourceSize.width > 0
                            ? Math.min(width * sourceSize.height / sourceSize.width, width * 0.75)
                            : 0
                        asynchronous: true
                        fillMode: Image.PreserveAspectFit
                        source: mediaItem.modelData.image ? mediaItem.modelData.url : ""
                    }
                    Rectangle {
                        id: mediaChip
                        visible: !mediaItem.modelData.image
                        width: Math.min(parent.width, chipLabel.implicitWidth + 2 * Theme.spaceSm)
                        height: chipLabel.implicitHeight + 2 * Theme.spaceXs
                        color: Theme.colorSurfaceAlt
                        border.width: Theme.borderWidth
                        border.color: Theme.colorBorder
                        radius: 0
                        Text {
                            id: chipLabel
                            anchors.centerIn: parent
                            text: mediaItem.modelData.name
                            color: Theme.colorLink
                            font.pixelSize: Theme.fontSmall
                        }
                        MouseArea {
                            anchors.fill: parent
                            cursorShape: Qt.PointingHandCursor
                            onClicked: Qt.openUrlExternally(mediaItem.modelData.url)
                        }
                    }
                }
            }

            // Copy buttons per fenced code block (Q4 rowCodeBlocks).
            Flow {
                width: parent.width
                spacing: Theme.spaceXs
                visible: row.codeBlocks.length > 0
                Repeater {
                    model: row.codeBlocks.length
                    delegate: HButton {
                        required property int index
                        text: row.codeBlocks.length > 1
                              ? qsTr("Copy code %1").arg(index + 1)
                              : qsTr("Copy code")
                        activeFocusOnTab: true
                        onClicked: row.transcript.copyText(row.codeBlocks[index])
                    }
                }
            }
            // Action bar: the Copy button's slot is always laid out, so
            // hover only fades it in and never changes the message height.
            Row {
                id: agentActions
                spacing: Theme.spaceSm
                Text {
                    text: row.stamp
                    visible: row.stamp.length > 0
                    color: Theme.colorTextDim
                    font.pixelSize: Theme.fontSmall
                    anchors.verticalCenter: parent.verticalCenter
                }
                HButton {
                    id: copyAgent
                    text: qsTr("Copy")
                    opacity: hover.hovered || activeFocus ? 1 : 0
                    enabled: hover.hovered || activeFocus
                    activeFocusOnTab: true
                    onClicked: row.transcript.copyText(row.raw)
                }
            }
        }
    }

    // ── tool: one bordered block per call (header + detail), collapsed; click or
    // Enter expands the raw payload. The header is the tool name and status;
    // the detail line is the command, or the live tail while the call runs. ──
    Component {
        id: toolRow
        Item {
            id: toolRoot
            property alias edit: detailEdit
            property alias rawToggle: rawBtn
            property alias resultItem: resultText
            // The open state lives in the transcript (card t_01bee4c7): every
            // block starts at its default, and Ctrl+O, Enter/Space or a click
            // set it per row.
            property bool open: row.transcript.blockOpen(row.rowId)
            // The raw JSON payload: hidden by default, toggled from the header.
            property bool rawOn: row.transcript.rawOn(row.rowId)
            width: row.width
            height: toolBlock.height + 2 * Theme.spaceXs

            function toggle() {
                row.transcript.focusRow(row.index)
                row.transcript.setBlockOpen(row.rowId, !toolRoot.open)
            }

            Rectangle {
                id: toolBlock
                y: Theme.spaceXs
                width: parent.width
                height: toolHead.height + toolDetail.height + termBlock.height + resultText.height + toolImage.height + detailEdit.height + Theme.spaceXs
                color: Theme.colorSurface
                border.width: Theme.borderWidth
                border.color: Theme.colorBorder

                Item {
                    id: toolHead
                    x: 0
                    y: 0
                    width: parent.width
                    height: Math.max(glyph.height, toolText.height) + 2 * Theme.spaceXs
                    activeFocusOnTab: true
                    Keys.onReturnPressed: toolRoot.toggle()
                    Keys.onEnterPressed: toolRoot.toggle()

                    Rectangle {
                        anchors.fill: parent
                        visible: toolHead.activeFocus
                        color: Theme.colorSurfaceHover
                        border.width: Theme.borderWidth
                        border.color: Theme.colorControlFocusBorder
                    }
                    Text {
                        id: glyph
                        x: Theme.spaceXs
                        anchors.verticalCenter: parent.verticalCenter
                        text: row.rowStatus === "failed" ? "✗"
                            : row.rowStatus === "completed" ? "✓"
                            : row.rowStatus === "running" || row.rowStatus === "streaming" ? "…"
                            : "·"
                        color: row.rowStatus === "failed" ? Theme.colorError
                             : row.rowStatus === "completed" ? Theme.colorSuccess
                             : Theme.colorTextDim
                        font.family: Theme.fontMonoFamily
                        font.pixelSize: Theme.fontSmall
                    }
                    Text {
                        id: toolText
                        anchors.left: glyph.right
                        anchors.leftMargin: Theme.spaceSm
                        width: toolHead.width - x - toggleGlyph.width - 2 * Theme.spaceXs
                            - (rawBtn.visible ? rawBtn.width + Theme.spaceSm : 0)
                        anchors.verticalCenter: parent.verticalCenter
                        text: row.plainText
                        elide: Text.ElideRight
                        textFormat: Text.PlainText
                        color: Theme.colorText
                        font.family: Theme.fontMonoFamily
                        font.pixelSize: Theme.fontSmall
                    }
                    Text {
                        id: toggleGlyph
                        anchors.right: parent.right
                        anchors.rightMargin: Theme.spaceXs
                        anchors.verticalCenter: parent.verticalCenter
                        text: toolRoot.open ? "▾" : "▸"
                        color: Theme.colorTextDim
                        font.pixelSize: Theme.fontSmall
                    }
                    MouseArea {
                        anchors.fill: parent
                        acceptedButtons: Qt.LeftButton | Qt.RightButton
                        cursorShape: Qt.PointingHandCursor
                        onClicked: (mouse) => {
                            if (mouse.button === Qt.RightButton)
                                row.transcript.openMenu(detailEdit, row.raw, mouse.x, mouse.y)
                            else
                                toolRoot.toggle()
                        }
                    }
                    // Header "raw" toggle: top right, only while the block is
                    // expanded. Shows or hides the raw JSON payload below.
                    Text {
                        id: rawBtn
                        visible: toolRoot.open
                        anchors.right: toggleGlyph.left
                        anchors.rightMargin: Theme.spaceSm
                        anchors.verticalCenter: parent.verticalCenter
                        text: "{ } raw"
                        color: toolRoot.rawOn ? Theme.colorText : Theme.colorTextDim
                        font.family: Theme.fontMonoFamily
                        font.pixelSize: Theme.fontSmall
                        MouseArea {
                            anchors.fill: parent
                            anchors.margins: -Theme.spaceXs
                            cursorShape: Qt.PointingHandCursor
                            onClicked: row.transcript.setRawOn(row.rowId, !toolRoot.rawOn)
                        }
                    }
                }
                // Command / live tail: one mono line under the header.
                Text {
                    id: toolDetail
                    x: Theme.spaceMd
                    y: toolHead.height
                    width: parent.width - 2 * Theme.spaceMd
                    height: visible ? implicitHeight : 0
                    visible: row.terminal === null && row.detail.length > 0
                    text: row.detail
                    elide: Text.ElideRight
                    textFormat: Text.PlainText
                    color: Theme.colorTextDim
                    font.family: Theme.fontMonoFamily
                    font.pixelSize: Theme.fontSmall
                }
                // Shell tool rows (card t_3db6ec4f): one line per command with a
                // monospace pipeline-marker column (`<` reads the previous
                // stdout, `>` feeds the next, `<>` both), the live tail while
                // the call runs, then the FULL output: stdout in the text
                // colour, stderr in the warning token, in a box that scrolls
                // past its cap. Rust decides every line; this only lays out.
                Column {
                    id: termBlock
                    x: Theme.spaceMd
                    y: toolDetail.y + toolDetail.height
                    width: parent.width - 2 * Theme.spaceMd
                    visible: row.terminal !== null
                    spacing: Theme.spaceXs

                    TextMetrics {
                        id: markerMetrics
                        font.family: Theme.fontMonoFamily
                        font.pixelSize: Theme.fontSmall
                        text: "<> "
                    }
                    Column {
                        id: termCmds
                        width: parent.width
                        Repeater {
                            model: row.terminal ? row.terminal.cmds : []
                            delegate: Row {
                                width: termCmds.width
                                Text {
                                    width: markerMetrics.advanceWidth
                                    text: modelData.m
                                    color: Theme.colorTextDim
                                    font.family: Theme.fontMonoFamily
                                    font.pixelSize: Theme.fontSmall
                                }
                                Text {
                                    id: cmdText
                                    width: parent.width - markerMetrics.advanceWidth - cmdExit.width
                                    text: modelData.t
                                    wrapMode: Text.WrapAnywhere
                                    textFormat: Text.PlainText
                                    color: Theme.colorText
                                    font.family: Theme.fontMonoFamily
                                    font.pixelSize: Theme.fontSmall
                                }
                                Text {
                                    id: cmdExit
                                    text: modelData.x === null ? "" : "exit " + modelData.x
                                    color: modelData.x === 0 ? Theme.colorSuccess : Theme.colorError
                                    font.family: Theme.fontMonoFamily
                                    font.pixelSize: Theme.fontSmall
                                }
                            }
                        }
                    }
                    Text {
                        id: termLive
                        width: parent.width
                        visible: text.length > 0
                        text: row.terminal && row.terminal.live ? row.terminal.live : ""
                        elide: Text.ElideRight
                        textFormat: Text.PlainText
                        color: Theme.colorTextDim
                        font.family: Theme.fontMonoFamily
                        font.pixelSize: Theme.fontSmall
                    }
                    Rectangle {
                        id: termOutBox
                        width: parent.width
                        visible: row.terminal !== null && row.terminal.out.length > 0
                        property real termOutCap: Theme.fontSmall * 14
                        height: visible ? Math.min(termOutCol.height + 2 * Theme.spaceXs, termOutCap) : 0
                        color: Theme.colorBackground
                        border.width: Theme.borderWidth
                        border.color: Theme.colorBorder

                        Flickable {
                            SmoothWheelHandler { flickable: termOutFlick }
                            id: termOutFlick
                            anchors.fill: parent
                            anchors.margins: Theme.spaceXs
                            clip: true
                            contentWidth: width
                            contentHeight: termOutCol.height
                            boundsBehavior: Flickable.StopAtBounds
                            ScrollBar.vertical: HScrollBar {
                                implicitWidth: Theme.spaceSm
                                height: termOutFlick.height
                                x: termOutFlick.width - width
                            }
                            Column {
                                id: termOutCol
                                width: termOutFlick.width
                                Repeater {
                                    model: row.terminal ? row.terminal.out : []
                                    delegate: Text {
                                        width: termOutCol.width
                                        text: modelData.t
                                        wrapMode: Text.WrapAnywhere
                                        textFormat: Text.PlainText
                                        color: modelData.e ? Theme.colorWarning : Theme.colorText
                                        font.family: Theme.fontMonoFamily
                                        font.pixelSize: Theme.fontSmall
                                    }
                                }
                            }
                        }
                    }
                    Text {
                        id: termFoot
                        width: parent.width
                        visible: text.length > 0
                        text: {
                            var t = row.terminal;
                            if (!t) return "";
                            var parts = [];
                            if (t.exit !== null && t.cmds.length > 1) parts.push("exit " + t.exit);
                            if (t.more > 0) parts.push("… " + t.more + " more lines (expand for the raw output)");
                            return parts.join("  ·  ");
                        }
                        textFormat: Text.PlainText
                        color: Theme.colorTextDim
                        font.family: Theme.fontMonoFamily
                        font.pixelSize: Theme.fontSmall
                    }
                }
                // Non-shell tool result text (expanded only): plain mono text,
                // wrapped, after the header and command line. The raw JSON
                // stays behind the header toggle.
                Text {
                    id: resultText
                    x: Theme.spaceMd
                    y: termBlock.y + termBlock.height
                    width: parent.width - 2 * Theme.spaceMd
                    height: visible ? implicitHeight + Theme.spaceXs : 0
                    visible: toolRoot.open && row.terminal === null && row.result.length > 0
                    text: row.result
                    wrapMode: Text.WrapAnywhere
                    textFormat: Text.PlainText
                    color: Theme.colorText
                    font.family: Theme.fontMonoFamily
                    font.pixelSize: Theme.fontSmall
                }
                // Host image a tool result produced or looked at (mobile #459).
                // file:// URL built per path segment so spaces and '#' survive.
                Image {
                    id: toolImage
                    visible: row.imagePath.length > 0 && status !== Image.Error
                    x: Theme.spaceMd
                    y: resultText.y + resultText.height
                    width: parent.width - 2 * Theme.spaceMd
                    height: status === Image.Ready && sourceSize.width > 0
                        ? Math.min(width * sourceSize.height / sourceSize.width, width * toolImage.maxAspect)
                        : 0
                    property real maxAspect: 0.75
                    asynchronous: true
                    fillMode: Image.PreserveAspectFit
                    source: row.imagePath.length > 0
                        ? "file://" + row.imagePath.split("/").map(encodeURIComponent).join("/")
                        : ""
                }
                TextEdit {
                    id: detailEdit
                    visible: toolRoot.open && toolRoot.rawOn
                    x: Theme.spaceMd
                    y: toolImage.y + toolImage.height
                    width: parent.width - 2 * Theme.spaceMd
                    height: visible ? contentHeight : 0
                    readOnly: true
                    selectByMouse: true
                    activeFocusOnPress: false
                    textFormat: TextEdit.PlainText
                    wrapMode: TextEdit.Wrap
                    text: row.raw
                    color: Theme.colorText
                    selectionColor: Theme.colorSelection
                    selectedTextColor: Theme.colorTextOnAccent
                    font.family: Theme.fontMonoFamily
                    font.pixelSize: Theme.fontSmall
                }
            }
        }
    }

    // ── system: dim, centered, small (a TextEdit so the notice is selectable) ──
    Component {
        id: systemRow
        Item {
            id: systemRoot
            property alias edit: systemEdit
            width: row.width
            height: systemEdit.height

            TextEdit {
                id: systemEdit
                width: parent.width
                height: contentHeight
                readOnly: true
                selectByMouse: true
                activeFocusOnPress: false
                textFormat: TextEdit.PlainText
                horizontalAlignment: TextEdit.AlignHCenter
                wrapMode: TextEdit.Wrap
                text: row.raw
                color: Theme.colorTextDim
                selectionColor: Theme.colorSelection
                selectedTextColor: Theme.colorTextOnAccent
                font.pixelSize: Theme.fontSmall
            }
        }
    }
}
