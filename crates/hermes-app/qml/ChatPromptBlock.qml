// Card Q10 inline prompt block: one pending approval or clarify request,
// rendered above the composer. Flat style: a 1px border in colorWarning for
// an approval and colorAccent for a clarify. The Chat bridge owns every
// value (QML is dumb): this block reads the parallel prompt rows at `index`
// and forwards the user's choice or text. Card Q10b: a multi-question
// clarify (promptQuestions non-empty) lays out one numbered section per
// question; the engine owns the drafts, so every edit is forwarded at once.
// Colors, fonts and spacing come only from the Theme singleton tokens.
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

import click.mmb2.hermarchy 1.0

Rectangle {
    id: block

    // Position in the bridge's prompt rows (oldest first).
    required property int index
    // The Chat bridge (ChatPromptList passes it down).
    required property var chat
    // The registry shell: keys a field does not take go back to it.
    required property var shell

    // The choice row, for keyboard and click checks (the smoke reads it).
    property alias choiceRowItem: choiceRow

    readonly property bool isApproval: chat.promptKinds[index] === "approval"
    readonly property string promptId: chat.promptIds[index] || ""
    // Card Q10b: the batch payload, or null for an approval / single clarify.
    readonly property var batch: parseBatch(chat.promptQuestions[index])
    readonly property bool isBatch: batch !== null
    readonly property int batchCount: isBatch ? batch.questions.length : 0
    readonly property var choices: isBatch ? [] : splitRow(chat.promptChoices[index])
    readonly property var labels: splitRow(chat.promptLabels[index])
    // The button text per offered choice (the label, else the raw value).
    readonly property var choiceLabels: choices.map(function (value, i) {
        return labels[i] || value
    })
    readonly property bool freeText: !isBatch && (chat.promptFlags[index] || "").indexOf("f") !== -1
    readonly property string hint: chat.promptHints[index] || ""
    readonly property string command: chat.promptDetails[index] || ""

    // The U+001F-joined rows the bridge publishes (choice text may hold
    // spaces or commas, so the separator is a control character).
    function splitRow(joined) {
        return joined && joined.length > 0 ? joined.split("\u001f") : []
    }

    function parseBatch(json) {
        return json && json.length > 0 ? JSON.parse(json) : null
    }

    // Card Q10b: the section at `position` (a question index), or null.
    function sectionAt(position) {
        for (let i = 0; i < sections.children.length; ++i) {
            const child = sections.children[i]
            if (child.qid !== undefined && child.position === position)
                return child
        }
        return null
    }

    // Card Q10b: the section that holds keyboard focus, or null.
    function focusedSection() {
        for (let i = 0; i < sections.children.length; ++i) {
            const child = sections.children[i]
            if (child.qid !== undefined && child.activeFocus)
                return child
        }
        return null
    }

    // Card t_1f7cf180: Tab (step +1) and Shift+Tab (step -1) move focus to the
    // next open question section. The bridge owns the wrap and the skip of
    // locked questions; QML only moves the focus. True when a section took it.
    function moveSection(step) {
        const current = focusedSection()
        const next = chat.promptSectionStep(block.index, current ? current.position : -1, step)
        if (next < 0)
            return false
        const section = sectionAt(next)
        if (!section)
            return false
        section.focusFirst()
        return true
    }

    // Card t_1f7cf180: Alt+digit (or a click) answers the Nth choice. The
    // bridge maps the digit (out-of-range ignored) and names the choice; a
    // batch answers the focused question, else the first open one. False when
    // the digit names no offered choice.
    function chooseDigit(digit) {
        if (isBatch) {
            const target = focusedSection() || firstOpenSection()
            const text = chat.promptChoiceAt(block.index, target ? target.position : -1, digit)
            if (!target || text.length === 0)
                return false
            chat.toggleClarifyChoice(promptId, target.qid, text)
            return true
        }
        const text = chat.promptChoiceAt(block.index, -1, digit)
        if (text.length === 0)
            return false
        if (isApproval)
            chat.answerApproval(promptId, text)
        else
            chat.answerClarify(promptId, text)
        return true
    }

    // Answer by choice value (`once`, `deny`, ...). False when not offered.
    function chooseValue(value) {
        const position = choices.indexOf(value)
        return position >= 0 && chooseDigit(position + 1)
    }

    // The Alt+digit range this prompt answers ("Alt+1–4"), from Rust. The
    // choice and question reads make the hint re-evaluate when the prompt
    // changes; an empty range means no choice hint at all.
    function choiceKeys() {
        chat.promptChoices[index]
        chat.promptQuestions[index]
        return chat.promptChoiceKeys(index)
    }

    // The keyboard hint line: the registry keys that answer this prompt.
    function hintText() {
        const keys = choiceKeys()
        const choose = keys.length > 0 ? qsTr("%1 choose").arg(keys) : ""
        var parts = []
        if (isApproval)
            parts = [qsTr("Alt+Y allow once"), qsTr("Alt+N deny"), choose,
                     qsTr("Tab moves focus here")]
        else if (isBatch)
            parts = [qsTr("Tab / Shift+Tab move between questions"), choose,
                     qsTr("Space toggles"), qsTr("Ctrl+Enter submits all"),
                     qsTr("Esc leaves an answer box")]
        else
            parts = [choose, qsTr("Tab moves focus here")]
        return parts.filter(function (part) { return part.length > 0 }).join(" · ")
    }

    // Card t_1f7cf180: Space toggles the multi-select chip that holds focus.
    // False (the key falls through) when no chip has focus or the question is
    // not an open multi-select.
    function toggleFocused() {
        for (let i = 0; i < sections.children.length; ++i) {
            const child = sections.children[i]
            if (child.qid === undefined)
                continue
            const chip = child.focusedChipIndex()
            if (chip < 0)
                continue
            if (!chat.promptCanToggle(block.index, child.position))
                return false
            chat.toggleClarifyChoice(promptId, child.qid, child.choiceText(chip))
            return true
        }
        return false
    }

    // The first question still open, or null when every question is locked.
    function firstOpenSection() {
        for (let i = 0; i < block.batchCount; ++i) {
            const section = sectionAt(i)
            if (section && !section.locked)
                return section
        }
        return null
    }

    // Free-text answer (single clarify only): trimmed, empty input is ignored.
    // The text stays until the card closes, so a refused send keeps it.
    property alias answerField: field
    function submitFreeText() {
        const text = field.text.trim()
        if (text.length === 0)
            return
        chat.answerClarify(promptId, text)
    }

    // The choice armed by Enter/Space (-1 when none). Drawn with the selected
    // fill; focus is drawn with the focus border, so the two never look alike.
    property int armedChoice: -1
    // A new prompt at this row starts unarmed and with an empty answer box.
    onPromptIdChanged: {
        armedChoice = -1
        field.clear()
    }

    // Card Q10b: Ctrl+Enter / the button. Refused until every question is
    // answered (the bridge holds the rule, card t_1f7cf180).
    function submitAll() {
        if (!isBatch || !chat.promptCanSubmit(block.index))
            return false
        chat.submitClarify(promptId)
        return true
    }

    // Tab lands on the first control: the first choice, or the answer field
    // when a clarify has no choices. A batch lands on its first section.
    function focusPrimary() {
        if (isBatch) {
            if (moveSection(1))
                return true
            // Card t_517f88be: the sections may not be laid out yet (a page
            // round-trip re-creates them). The block takes focus instead, so
            // Tab still lands inside the prompt and the next Tab finds a section.
            block.forceActiveFocus()
            return true
        }
        if (choiceRow.focusFirst())
            return true
        if (block.freeText)
            field.forceActiveFocus()
        else
            block.forceActiveFocus()
        return true
    }

    // Esc in an answer box: focus returns to the block. False when no box
    // holds focus, so the key falls through to the chat escape.
    function leaveField() {
        const current = focusedSection()
        if (!chat.promptCanLeave(block.index, current ? current.position : -1))
            return false
        block.forceActiveFocus()
        return true
    }

    // Keys a text box does not handle itself go to the registry: Tab (and
    // Shift+Tab, which Qt reports as Backtab), Esc, Ctrl+Enter, and Alt chords.
    function forwardKey(event) {
        const k = event.key
        const alt = (event.modifiers & Qt.AltModifier) !== 0
        const ctrlEnter = (k === Qt.Key_Return || k === Qt.Key_Enter)
                && (event.modifiers & Qt.ControlModifier) !== 0
        if (k !== Qt.Key_Tab && k !== Qt.Key_Backtab && k !== Qt.Key_Escape && !alt && !ctrlEnter)
            return
        const key = k === Qt.Key_Backtab ? Qt.Key_Tab : k
        const mods = k === Qt.Key_Backtab ? (event.modifiers | Qt.ShiftModifier) : event.modifiers
        if (shell.handleKey(key, mods, event.text))
            event.accepted = true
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
            visible: !block.isBatch
            text: block.isApproval ? qsTr("Approval needed") : chat.promptTitles[block.index]
            wrapMode: Text.Wrap
            font.pixelSize: Theme.fontDefault
            font.bold: true
            color: block.isApproval ? Theme.colorWarning : Theme.colorText
        }

        // ── batch: the count title and progress line ──
        Label {
            Layout.fillWidth: true
            visible: block.isBatch
            text: qsTr("Hermes has %1 questions").arg(block.batchCount)
            font.pixelSize: Theme.fontDefault
            font.bold: true
            color: Theme.colorText
        }
        Label {
            Layout.fillWidth: true
            visible: block.isBatch
            text: qsTr("%1 of %2 answered").arg(block.isBatch ? block.batch.answered : 0)
                .arg(block.batchCount)
            font.pixelSize: Theme.fontSmall
            color: Theme.colorTextDim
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
                activeFocusOnTab: true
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

        // ── choices: one button per offered answer, in the gateway's order.
        // One line each, never wrapped or hidden: the row scrolls sideways
        // (mobile parity, card t_eb1bd4f5). Every click answers the prompt. ──
        HChoiceRow {
            id: choiceRow
            Layout.fillWidth: true
            visible: !block.isBatch
            labels: block.choiceLabels
            // No accent-filled default: the first choice is not pre-chosen.
            primaryIndex: -1
            selectedIndex: block.armedChoice
            // A click answers; Enter/Space arm the focused choice first, and
            // a second Enter/Space on the armed choice answers (Alt+digit too).
            armOnKey: true
            alwaysPick: true
            onKeySelected: (index) => block.armedChoice = index
            onPicked: (index) => {
                block.armedChoice = -1
                block.chooseDigit(index + 1)
            }
        }

        // ── card Q10b: one section per question, numbered "1/3 …". The
        // Repeater's count is stable; every section reads its question
        // through a binding, so a bridge update never rebuilds a box that
        // holds focus. ──
        ColumnLayout {
            id: sections
            Layout.fillWidth: true
            visible: block.isBatch
            spacing: Theme.spaceSm

            Repeater {
                model: block.batchCount

                delegate: FocusScope {
                    id: section
                    required property int index

                    readonly property int position: index
                    readonly property var question: block.isBatch ? block.batch.questions[index] : ({})
                    readonly property string qid: question.qid || ""
                    readonly property bool locked: question.lock !== "open"
                    readonly property int choiceCount: (question.choices || []).length
                    readonly property bool multi: question.multiSelect === true

                    function choiceText(position) {
                        return (question.choices || [])[position]
                    }

                    function focusFirst() {
                        if (chips.count > 0 && !section.locked)
                            chips.itemAt(0).forceActiveFocus()
                        else if (!section.locked)
                            answerBox.forceActiveFocus()
                        else
                            section.forceActiveFocus()
                    }

                    // Card t_1f7cf180: the chip that holds focus, or -1.
                    function focusedChipIndex() {
                        for (let i = 0; i < chips.count; ++i) {
                            if (chips.itemAt(i) && chips.itemAt(i).activeFocus)
                                return i
                        }
                        return -1
                    }

                    Layout.fillWidth: true
                    implicitHeight: sectionCol.implicitHeight

                    ColumnLayout {
                        id: sectionCol
                        anchors.fill: parent
                        spacing: Theme.spaceSm

                        Label {
                            Layout.fillWidth: true
                            text: (section.position + 1) + "/" + block.batchCount + "  " + section.question.question
                            wrapMode: Text.Wrap
                            font.pixelSize: Theme.fontDefault
                            font.bold: true
                            color: section.locked ? Theme.colorTextDim : Theme.colorText
                        }

                        // A locked question: read-only, dimmed, with its answer.
                        Label {
                            Layout.fillWidth: true
                            visible: section.locked
                            text: section.question.lock === "answered"
                                  ? qsTr("Answered: %1").arg(section.question.locked)
                                  : qsTr("Skipped")
                            wrapMode: Text.Wrap
                            font.pixelSize: Theme.fontSmall
                            color: Theme.colorTextDim
                        }

                        Label {
                            Layout.fillWidth: true
                            visible: !section.locked && section.multi
                            text: qsTr("Select all that apply")
                            font.pixelSize: Theme.fontSmall
                            color: Theme.colorTextDim
                        }

                        // Card t_a80f1d9b: the chips are one line each and scroll
                        // sideways, like the single-choice row. Each click toggles
                        // its chip; Space on a chip is the registry toggle (card
                        // t_1f7cf180), accepted here so one press toggles once.
                        HChoiceRow {
                            id: chips
                            Layout.fillWidth: true
                            visible: !section.locked
                            labels: section.question.choices || []
                            multi: true
                            selectedTexts: section.question.selected || []
                            tabStops: false
                            onPicked: (index, text) => chat.toggleClarifyChoice(block.promptId, section.qid, text)
                            onSpaceToggled: (index, event) => {
                                if (section.multi && shell.handleKey(Qt.Key_Space, event.modifiers, event.text))
                                    event.accepted = true
                            }
                        }

                        HTextField {
                            id: answerBox
                            Layout.fillWidth: true
                            visible: !section.locked
                            text: section.question.text || ""
                            placeholderText: section.choiceCount === 0
                                             ? qsTr("Type an answer")
                                             : qsTr("Other (optional)")
                            activeFocusOnTab: false
                            onTextEdited: chat.setClarifyText(block.promptId, section.qid, text)
                            // Enter leaves the box for the next question; Tab and
                            // the other registry keys reach the shell.
                            onAccepted: block.moveSection(1)
                            Keys.onPressed: (event) => block.forwardKey(event)
                        }
                    }
                }
            }
        }

        // ── batch: submit all (enabled when complete) and dismiss ──
        RowLayout {
            Layout.fillWidth: true
            visible: block.isBatch
            spacing: Theme.spaceSm

            HButton {
                text: qsTr("Submit all")
                // Primary (accent fill) only when it can submit: a disabled
                // primary would put the dimmed label on the accent fill.
                primary: block.isBatch && block.batch.complete
                enabled: block.isBatch && block.batch.complete
                activeFocusOnTab: true
                onClicked: block.submitAll()
            }
            HButton {
                text: qsTr("Dismiss")
                activeFocusOnTab: true
                onClicked: chat.dismissClarify(block.promptId)
            }
            Item { Layout.fillWidth: true }
        }

        // ── clarify free text (single): Enter submits (mobile parity: every
        // clarify accepts a typed answer) ──
        HTextField {
            id: field
            Layout.fillWidth: true
            visible: !block.isApproval && block.freeText
            placeholderText: qsTr("Type an answer, then press Enter")
            activeFocusOnTab: true
            onAccepted: block.submitFreeText()
        }

        // ── keyboard hint: the registry keys that answer this prompt. The
        // choice range comes from the bridge, so it matches the digits that
        // actually answer (Alt+1..9, capped) and is omitted with no choices.
        Label {
            Layout.fillWidth: true
            text: block.hintText()
            wrapMode: Text.Wrap
            font.pixelSize: Theme.fontSmall
            color: Theme.colorTextDim
        }
    }
}
