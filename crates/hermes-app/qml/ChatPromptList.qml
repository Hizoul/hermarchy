// Card Q10 inline prompts: the stack of pending approval / clarify blocks
// that sits at the bottom of the chat transcript, above the composer. One
// ChatPromptBlock per pending prompt, oldest first. The keyboard acts on the
// FIRST block: `command()` runs a registry prompt command (chat.prompt_*)
// against it and reports whether the command had a target.
import QtQuick
import QtQuick.Layouts

import click.mmb2.hermarchy 1.0

ColumnLayout {
    id: list

    // The Chat bridge.
    required property var chat
    // The registry shell (card Q10b: text boxes forward their keys to it).
    required property var shell

    spacing: Theme.spaceSm
    visible: chat.promptIds.length > 0

    Repeater {
        id: blocks
        model: list.chat.promptIds.length

        ChatPromptBlock {
            chat: list.chat
            shell: list.shell
            Layout.fillWidth: true
        }
    }

    // The block shown at `position` (oldest first), or null. Blocks are
    // looked up among the list's children (the Repeater's own itemAt() is
    // not reliable before the layout pass, and the smoke never shows).
    function blockAt(position) {
        for (let i = 0; i < list.children.length; ++i) {
            const child = list.children[i]
            if (child.promptId !== undefined && child.index === position)
                return child
        }
        return null
    }

    // Live delegate count (the smoke reads it; ChatScreen does not).
    readonly property int blockCount: blocks.count

    // Run a registry prompt command on the first pending prompt. False when
    // the command is not a prompt command or the target cannot take it (an
    // allow-once on a clarify, for example), so the key falls through.
    function command(name) {
        const head = list.blockAt(0)
        if (!head)
            return false
        switch (name) {
        // Card t_1f7cf180: the digit keys map through the bridge (out-of-range
        // digits are ignored there); the block only applies the answer.
        case "chat.prompt_choice_1": return head.chooseDigit(1)
        case "chat.prompt_choice_2": return head.chooseDigit(2)
        case "chat.prompt_choice_3": return head.chooseDigit(3)
        case "chat.prompt_choice_4": return head.chooseDigit(4)
        case "chat.prompt_allow_once": return head.chooseValue("once")
        case "chat.prompt_deny": return head.chooseValue("deny")
        case "chat.prompt_choice_5": return head.chooseDigit(5)
        case "chat.prompt_choice_6": return head.chooseDigit(6)
        case "chat.prompt_choice_7": return head.chooseDigit(7)
        case "chat.prompt_choice_8": return head.chooseDigit(8)
        case "chat.prompt_choice_9": return head.chooseDigit(9)
        // Card Q10b batch keys: Tab / Shift+Tab step between questions, Ctrl+Enter
        // submits all (only when complete), Esc leaves an answer box.
        case "chat.prompt_focus":
            return head.focusPrimary() !== false
        case "chat.prompt_focus_prev":
            return head.isBatch && head.moveSection(-1)
        case "chat.prompt_submit":
            return head.submitAll()
        case "chat.prompt_escape":
            return head.leaveField()
        // Card t_1f7cf180: Space toggles the focused multi-select chip.
        case "chat.prompt_toggle":
            return head.toggleFocused()
        default:
            return false
        }
    }
}
