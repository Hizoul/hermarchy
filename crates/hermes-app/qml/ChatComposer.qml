// Card t_3db2cca7: the chat composer ChatScreen hosts (and ChatSmoke drives
// under test). A themed TextArea whose key policy decides which keys the
// Rust registry takes before the text field does; every other key is typed.
//
// Keys forwarded to the shell sink (registry first, `accepted` when handled):
// Shift+Enter (send / steer), recall keys, PgUp/PgDn from an empty field, Tab /
// Backtab and Alt chords while a prompt waits, and the slash popup's keys.
// A Space while a prompt waits is forwarded too: when a prompt consumes it
// (a focused multi-select chip toggles) the composer must not type it, and
// when the sink declines it the Space is typed as usual. The slash popup
// keeps its own typed-filter Space, so it is not forwarded while open.
import QtQuick
import QtQuick.Controls

import com.m57.rustyhermes 1.0

HTextArea {
    id: composer

    // The Chat bridge (prompt state, drafts, recall) and the shell key sink
    // the registry keys route through.
    required property var chat
    required property var shell

    // True while the slash-command popup is open (it takes its keys first).
    property bool slashOpen: false

    // Q6 drafts: the session key the text belongs to, and the guard that
    // stops a draft swap from saving itself back.
    property string draftKey: ""
    property bool restoringDraft: false

    wrapMode: TextArea.Wrap
    activeFocusOnTab: true

    onTextChanged: {
        if (!restoringDraft)
            chat.setDraft(draftKey, composer.text)
    }

    Keys.onPressed: (event) => {
        const k = event.key
        const shift = (event.modifiers & Qt.ShiftModifier) !== 0
        let forward = false
        if ((k === Qt.Key_Return || k === Qt.Key_Enter) && shift) {
            // Shift+Enter sends, or steers a running turn (registry
            // chat.send). A plain Enter is not forwarded: the TextArea types
            // the newline natively.
            forward = true
        } else if ((k === Qt.Key_Return || k === Qt.Key_Enter) && (event.modifiers & Qt.AltModifier)) {
            // Alt+Enter queues the draft behind the running turn (registry
            // chat.queue). The TextArea would otherwise type a newline.
            forward = true
        } else if (k === Qt.Key_Up || k === Qt.Key_Down) {
            // Recall from an empty composer, or keep walking a recalled
            // message; typed text keeps the caret keys.
            forward = chat.composerRecalled || composer.text.length === 0
        } else if (k === Qt.Key_PageUp || k === Qt.Key_PageDown) {
            // Q5: PgUp/PgDn scroll the transcript from an EMPTY composer (a
            // typed draft keeps them for the caret).
            forward = composer.text.length === 0
        }
        // Q10: while a prompt waits, Tab (focus into the prompt) and every
        // Alt chord (Alt+Y/N, Alt+1..9) reach the registry even from here.
        if (chat.promptIds.length > 0
                && (k === Qt.Key_Tab || k === Qt.Key_Backtab || (event.modifiers & Qt.AltModifier)))
            forward = true
        // t_3db2cca7: a plain Space while a prompt waits asks the registry
        // first (chat.prompt_toggle); a consumed Space is never typed.
        if (chat.promptIds.length > 0 && k === Qt.Key_Space && !slashOpen
                && (event.modifiers & (Qt.ControlModifier | Qt.AltModifier | Qt.MetaModifier)) === 0)
            forward = true
        // Q11: an open slash popup takes its keys from the composer (Up/Down
        // select, Tab/Enter complete, Esc closes). Shift+Enter still sends.
        if (slashOpen
                && (k === Qt.Key_Up || k === Qt.Key_Down || k === Qt.Key_Tab
                    || k === Qt.Key_Backtab || k === Qt.Key_Escape
                    || ((k === Qt.Key_Return || k === Qt.Key_Enter) && !shift)))
            forward = true
        // Shift+Tab arrives as Backtab; the registry knows Tab+Shift.
        // Guard: a key that arrives without a shell sink (seen in the live app
        // as "Cannot read property 'handleKey' of undefined") falls through to
        // the TextArea instead of throwing. Root cause not yet reproduced.
        if (forward && shell && shell.handleKey(k === Qt.Key_Backtab ? Qt.Key_Tab : k,
                                       k === Qt.Key_Backtab ? (event.modifiers | Qt.ShiftModifier) : event.modifiers,
                                       event.text))
            event.accepted = true
    }
}
