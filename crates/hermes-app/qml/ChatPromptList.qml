// Card Q10 inline prompts: the stack of pending approval / clarify blocks
// that sits at the bottom of the chat transcript, above the composer. One
// ChatPromptBlock per pending prompt, oldest first. The keyboard acts on the
// FIRST block: `command()` runs a registry prompt command (chat.prompt_*)
// against it and reports whether the command had a target.
import QtQuick
import QtQuick.Layouts

ColumnLayout {
    id: list

    // The Chat bridge.
    required property var chat

    spacing: Theme.spaceSm
    visible: chat.promptIds.length > 0

    Repeater {
        id: blocks
        model: list.chat.promptIds.length

        ChatPromptBlock {
            chat: list.chat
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
        case "chat.prompt_choice_1": return head.choose(0)
        case "chat.prompt_choice_2": return head.choose(1)
        case "chat.prompt_choice_3": return head.choose(2)
        case "chat.prompt_choice_4": return head.choose(3)
        case "chat.prompt_allow_once": return head.chooseValue("once")
        case "chat.prompt_deny": return head.chooseValue("deny")
        case "chat.prompt_focus":
            head.focusPrimary()
            return true
        default:
            return false
        }
    }
}
