// Card Q10 inline prompt block: one pending approval or clarify question,
// rendered above the composer. Flat style: a 1px border in colorWarning for
// an approval and colorAccent for a clarify. The Chat bridge owns every
// value (QML is dumb): this block reads the parallel prompt rows at `index`
// and forwards the user's choice or text. Colors, fonts and spacing come
// only from the Theme singleton tokens.
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

import com.m57.rustyhermes 1.0

Rectangle {
    id: block

    // Position in the bridge's prompt rows (oldest first).
    required property int index
    // The Chat bridge (ChatPromptList passes it down).
    required property var chat

    readonly property bool isApproval: chat.promptKinds[index] === "approval"
    readonly property string promptId: chat.promptIds[index] || ""
    readonly property var choices: splitRow(chat.promptChoices[index])
    readonly property var labels: splitRow(chat.promptLabels[index])
    readonly property bool freeText: (chat.promptFlags[index] || "").indexOf("f") !== -1
    readonly property string hint: chat.promptHints[index] || ""
    readonly property string command: chat.promptDetails[index] || ""

    // The U+001F-joined rows the bridge publishes (choice text may hold
    // spaces or commas, so the separator is a control character).
    function splitRow(joined) {
        return joined && joined.length > 0 ? joined.split("\u001f") : []
    }

    // Answer by choice position. False when there is no such choice.
    function choose(position) {
        if (position < 0 || position >= choices.length)
            return false
        if (isApproval)
            chat.answerApproval(promptId, choices[position])
        else
            chat.answerClarify(promptId, choices[position])
        return true
    }

    // Answer by choice value (`once`, `deny`, ...). False when not offered.
    function chooseValue(value) {
        return choose(choices.indexOf(value))
    }

    // Free-text answer (clarify only): trimmed, empty input is ignored.
    property alias answerField: field
    function submitFreeText() {
        const text = field.text.trim()
        if (text.length === 0)
            return
        chat.answerClarify(promptId, text)
        field.clear()
    }

    // Tab lands on the first control: the first choice, or the answer field
    // when a clarify has no choices.
    function focusPrimary() {
        if (buttons.count > 0)
            buttons.itemAt(0).forceActiveFocus()
        else if (block.freeText)
            field.forceActiveFocus()
    }

    color: Theme.colorSurface
    border.width: Theme.borderWidth
    border.color: isApproval ? Theme.colorWarning : Theme.colorAccent
    radius: Theme.radiusMd
    implicitHeight: content.implicitHeight + 2 * Theme.spaceSm

    ColumnLayout {
        id: content
        anchors.fill: parent
        anchors.margins: Theme.spaceSm
        spacing: Theme.spaceSm

        // ── title: the approval heading, or the clarify question ──
        Label {
            Layout.fillWidth: true
            text: block.isApproval ? qsTr("Approval needed") : chat.promptTitles[block.index]
            wrapMode: Text.Wrap
            font.pixelSize: Theme.fontDefault
            font.bold: true
            color: block.isApproval ? Theme.colorWarning : Theme.colorText
        }

        // ── approval: the description, then the command in a mono block ──
        Label {
            Layout.fillWidth: true
            visible: block.isApproval
            text: chat.promptTitles[block.index]
            wrapMode: Text.Wrap
            font.pixelSize: Theme.fontSmall
            color: Theme.colorText
        }

        Rectangle {
            Layout.fillWidth: true
            visible: block.isApproval && block.command.length > 0
            color: Theme.colorSurfaceAlt
            radius: Theme.radiusSm
            implicitHeight: commandEdit.contentHeight + 2 * Theme.spaceSm

            // Selectable and copyable: a read-only TextEdit, not a Label.
            TextEdit {
                id: commandEdit
                x: Theme.spaceSm
                y: Theme.spaceSm
                width: parent.width - 2 * Theme.spaceSm
                height: contentHeight
                readOnly: true
                selectByMouse: true
                activeFocusOnPress: true
                textFormat: TextEdit.PlainText
                wrapMode: TextEdit.WrapAnywhere
                text: block.command
                color: Theme.colorText
                selectionColor: Theme.colorSelection
                selectedTextColor: Theme.colorTextOnAccent
                font.family: Theme.fontMonoFamily
                font.pixelSize: Theme.fontSmall
            }
        }

        // ── smart-denied hint (approval) ──
        Label {
            Layout.fillWidth: true
            visible: block.hint.length > 0
            text: block.hint
            wrapMode: Text.Wrap
            font.pixelSize: Theme.fontSmall
            color: Theme.colorWarning
        }

        // ── choices: one button per offered answer, in the gateway's order ──
        Flow {
            Layout.fillWidth: true
            spacing: Theme.spaceSm

            Repeater {
                id: buttons
                model: block.choices.length
                delegate: HButton {
                    required property int index
                    text: block.labels[index]
                    primary: !block.isApproval && index === 0
                    activeFocusOnTab: true
                    onClicked: block.choose(index)
                }
            }
        }

        // ── clarify free text: Enter submits (mobile parity: every clarify
        // accepts a typed answer) ──
        HTextField {
            id: field
            Layout.fillWidth: true
            visible: !block.isApproval && block.freeText
            placeholderText: qsTr("Type an answer, then press Enter")
            activeFocusOnTab: true
            onAccepted: block.submitFreeText()
        }

        // ── keyboard hint: the registry keys that answer this prompt ──
        Label {
            Layout.fillWidth: true
            text: block.isApproval
                  ? qsTr("Alt+Y allow once · Alt+N deny · Alt+1–4 choose · Tab moves focus here")
                  : qsTr("Alt+1–4 choose · Tab moves focus here")
            wrapMode: Text.Wrap
            font.pixelSize: Theme.fontSmall
            color: Theme.colorTextDim
        }
    }
}
