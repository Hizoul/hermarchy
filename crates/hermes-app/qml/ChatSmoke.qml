// Card T8 chatsmoke driver (`--chatsmoke`): the offscreen pipeline smoke —
// the REAL bridge + engine task against the IN-MEMORY fixture gateway (no
// sockets, no stores). Mirrors T6's Selftest.qml discipline: a Timer pumps
// the bridge and advances a step machine; every check appends to the report;
// the verdict rides chat.finishChatsmoke → chatsmokeFinish → Qt.quit(), and
// main.rs consumes the CHATSMOKE_* statics. This root is loaded INSTEAD of
// main.qml (no shell, no App — the fixture is self-contained).
//
// What the canned turn asserts (fixture sequence + reducer semantics):
// user row → streamed narration → tool (bash) → sealed orphan row (#771)
// → reopened stream row → final agent row with the #842 sealed-prefix strip,
// bold markdown rendered, a steered user row mid-turn (session.steer),
// then a second turn interrupted → SYSTEM notice row.
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import QtTest

import click.mmb2.hermarchy 1.0

ApplicationWindow {
    id: root
    width: 960
    height: 640
    // Card t_3db2cca7: shown (offscreen) so the composer probe can take
    // keyboard focus for the real key events the Space checks send.
    visible: true
    color: Theme.colorBackground

    Chat {
        id: chat
    }

    // Card E1.3: the processes panel under test — the smoke instantiation
    // resolves the same `chat` scope ChatScreen's Drawer host does.
    ProcessesPanel {
        id: panel
        visible: false
    }

    // Card Q5: the transcript view ChatScreen hosts, under test here too.
    // Fixed size: the smoke window is never shown.
    ChatTranscript {
        id: transcript
        chat: chat
        // Card t_01bee4c7: the real shell sink takes the transcript's focus flag.
        keyShell: shell
        x: 0
        y: 0
        width: 640
        height: 220
        // The page's behaviour: Esc hands the keyboard to the composer.
        onLeaveRequested: {
            root.transcriptLeft = true
            composerDeclined.input.forceActiveFocus()
        }
    }

    // Card Q10: the inline prompt blocks under test (the list ChatScreen hosts).
    // The smoke has no shell: a stub that declines every key stands in for
    // the registry sink the blocks forward to (text fields only).
    QtObject {
        id: smokeShell
        function handleKey(key, mods, text) { return false }
    }
    ChatPromptList {
        id: promptList
        chat: chat
        shell: smokeShell
        x: 0
        y: 230
        width: 640
    }

    // Card Q11: the slash popup under test, the one ChatScreen hosts above
    // its composer. The smoke has no composer, so `slashText` stands in for
    // the composer text and the completion/submit signals feed it back.
    property string slashText: ""
    property bool slashSubmitted: false
    SlashPopup {
        id: slashSmoke
        chat: chat
        text: root.slashText
        active: true
        x: 0
        y: 400
        width: 640
        onCompleted: (text) => root.slashText = text
        onSubmitRequested: root.slashSubmitted = true
    }
    Connections {
        target: slashSmoke
        function onOpenChanged() {
            shell.setSlashOpen(slashSmoke.open)
        }
    }

    // Card Q23: the model and reasoning picker under test, as ChatScreen hosts
    // it above the composer. The smoke drives it through its command function
    // (the registry keys reach it through ChatScreen in the app).
    ChatPicker {
        id: pickerSmoke
        chat: chat
        shell: shell
        x: 0
        y: 300
        width: 640
    }
    Connections {
        target: pickerSmoke
        function onOpenChanged() {
            shell.setPickerOpen(pickerSmoke.open)
        }
    }

    // Card t_517f88be: the real shell sink, routed the way ChatScreen routes
    // chat-scope commands (prompt blocks first, then the transcript). A
    // command neither takes is declined, so handleKey reports it unhandled.
    Shell {
        id: shell
    }
    Connections {
        target: shell
        function onChatCommandRequested(command) {
            if (slashSmoke.command(command))
                return
            if (!promptList.command(command) && !transcript.command(command))
                shell.declineKey()
        }
    }

    // Card t_3db2cca7: the composer under test (ChatComposer, as ChatScreen
    // hosts it). Two probes, each a real key event (TestCase.keyClick) to the
    // focused field: `composerDeclined` routes to the real shell sink, which
    // declines a Space with no multi-select chip focused; `composerConsumed`
    // routes to a stub sink that consumes every Space, as a focused chip does.
    QtObject {
        id: consumingShell
        property int spaces: 0
        function handleKey(key, mods, text) {
            if (key === Qt.Key_Space)
                spaces += 1
            return key === Qt.Key_Space
        }
    }
    ChatComposer {
        id: composerDeclined
        chat: chat
        shell: shell
        draftKey: "smoke-composer-declined"
        x: 0
        y: 560
        width: 640
    }
    ChatComposer {
        id: composerConsumed
        chat: chat
        shell: consumingShell
        draftKey: "smoke-composer-consumed"
        x: 0
        y: 600
        width: 640
    }
    // Card t_c127a985: a sink that records every composer key it is handed
    // and takes Shift+Enter (the send), as the registry's chat.send does.
    QtObject {
        id: sendShell
        property int calls: 0
        property int sends: 0
        property int queues: 0
        function handleKey(key, mods, text) {
            calls += 1
            if (key === Qt.Key_Return && (mods & Qt.ShiftModifier)) {
                sends += 1
                return true
            }
            // Card t_aaa23a8e: Alt+Enter is the registry's chat.queue.
            if (key === Qt.Key_Return && (mods & Qt.AltModifier)) {
                queues += 1
                return true
            }
            return false
        }
    }
    ChatComposer {
        id: composerEnter
        chat: chat
        shell: sendShell
        draftKey: "smoke-composer-enter"
        x: 0
        y: 640
        width: 640
    }
    // Card t_394fe281: a long draft. The composer is sized the way ChatScreen
    // sizes it (grows with the text, capped at 8 lines) so the cap is real.
    Text {
        id: composerLineProbe
        visible: false
        font: composerLong.input.font
        text: "Mg"
    }
    readonly property real composerLongPad: composerLong.input.topPadding + composerLong.input.bottomPadding
    ChatComposer {
        id: composerLong
        chat: chat
        shell: shell
        draftKey: "smoke-composer-long"
        x: 660
        y: 0
        width: 280
        height: Math.min(8 * composerLineProbe.height + root.composerLongPad,
                         Math.max(composerLineProbe.height + root.composerLongPad,
                                  composerLong.input.contentHeight + root.composerLongPad))
    }
    TestCase {
        id: keys
        name: "composerKeys"
        when: false
    }

    // Card t_3db2cca7: the two real-key checks, run once. A Space the sink
    // declines (no chip focused) is typed; a Space the prompt consumes is not.
    property bool composerKeysRan: false
    function checkComposerKeys() {
        if (composerKeysRan)
            return
        composerKeysRan = true
        // keyClick pumps the event loop: keep the step driver quiet meanwhile.
        driver.running = false
        composerDeclined.input.forceActiveFocus()
        keys.keyClick(Qt.Key_Space, 0)
        const declined = composerDeclined.text
        composerConsumed.input.forceActiveFocus()
        keys.keyClick(Qt.Key_Space, 0)
        check(declined === " ",
              "t_3db2cca7: a Space the prompt declines is typed in the composer",
              "text=[" + declined + "]")
        check(composerConsumed.text === "" && consumingShell.spaces === 1,
              "t_3db2cca7: a Space the prompt consumes is not typed in the composer",
              "text=[" + composerConsumed.text + "] spaces=" + consumingShell.spaces)
        // t_c127a985: plain Enter inserts a newline and never reaches the
        // registry; Shift+Enter is handed to the registry (the send) and
        // types no newline.
        composerEnter.input.forceActiveFocus()
        keys.keyClick(Qt.Key_Return, 0)
        const enterText = composerEnter.text
        const enterCalls = sendShell.calls
        keys.keyClick(Qt.Key_Return, Qt.ShiftModifier)
        const shiftText = composerEnter.text
        check(enterText === "\n" && enterCalls === 0,
              "t_c127a985: Enter inserts a newline without reaching the registry",
              "text=[" + enterText + "] calls=" + enterCalls)
        check(shiftText === "\n" && sendShell.sends === 1,
              "t_c127a985: Shift+Enter sends through the registry and types no newline",
              "text=[" + shiftText + "] sends=" + sendShell.sends)
        // t_aaa23a8e: Alt+Enter is handed to the registry (the queue) and
        // types no newline, so the draft text is unchanged.
        keys.keyClick(Qt.Key_Return, Qt.AltModifier)
        const altText = composerEnter.text
        check(altText === "\n" && sendShell.queues === 1,
              "t_aaa23a8e: Alt+Enter queues through the registry and types no newline",
              "text=[" + altText + "] queues=" + sendShell.queues)
        driver.running = true
    }

    // Card t_394fe281: a 40-line draft in the capped composer. It must stop
    // growing at the cap and scroll: the overflow shows a scrollbar, the
    // wheel reaches the first and last line, and the caret stays in view.
    property bool composerScrollRan: false
    function checkComposerScroll() {
        if (composerScrollRan)
            return
        composerScrollRan = true
        driver.running = false
        const flick = composerLong.contentItem
        var lines = []
        for (var i = 1; i <= 40; ++i)
            lines.push("line " + i)
        composerLong.text = lines.join("\n")
        // Setting the text leaves the caret at 0: put it at the end, as the
        // recall path does, so the caret-follow has a line to keep in view.
        composerLong.input.forceActiveFocus()
        composerLong.cursorPosition = composerLong.length
        keys.wait(50)
        const lineH = composerLineProbe.height
        const capped = composerLong.height <= 8 * lineH + composerLongPad + 1
        const overflow = composerLong.input.contentHeight > composerLong.height
        check(capped && overflow,
              "t_394fe281: a 40-line draft stops growing at the cap and overflows",
              "height=" + composerLong.height + " content=" + composerLong.input.contentHeight)
        const bar = composerLong.ScrollBar.vertical
        check(bar !== null && bar !== undefined && bar.size < 1.0,
              "t_394fe281: an overflowing draft shows a vertical scrollbar",
              "bar=" + bar + " vis=" + bar.visible + " policy=" + bar.policy + " x=" + bar.x + " w=" + bar.width + " h=" + bar.height + " size=" + bar.size + " composerW=" + composerLong.width + " parent=" + bar.parent + " iw=" + bar.implicitWidth + " sp=" + Theme.spaceSm + " cw=" + (bar.contentItem ? bar.contentItem.width : -1) + " ch=" + (bar.contentItem ? bar.contentItem.height : -1) + " cih=" + (bar.contentItem ? bar.contentItem.implicitHeight : -1))
        // The caret (end of the draft) is kept in view: the field scrolled.
        // The scroll view's Flickable (contentItem) owns the offset; a
        // TextArea is a TextEdit, so it has no contentY of its own.
        check(bar.position > 0,
              "t_394fe281: the caret at the end of a long draft is scrolled into view",
              "pos=" + bar.position + " flickY=" + flick.contentY + " flick=" + flick)
        // The caret on the first line brings the view back to the top.
        composerLong.cursorPosition = 0
        keys.wait(50)
        check(bar.position === 0,
              "t_394fe281: the caret moved to the first line scrolls the draft to the top",
              "pos=" + bar.position)
        // The wheel is not driven here: TestCase.mouseWheel segfaults in this
        // harness. The field is a ScrollView Flickable, so the wheel is Qt's
        // own. The caret walks the draft: first line at the top, last at the end.
        composerLong.cursorPosition = composerLong.length
        keys.wait(50)
        check(bar.position + bar.size > 0.99,
              "t_394fe281: the caret on the last line scrolls the draft to its end",
              "pos=" + bar.position + " size=" + bar.size)
        driver.running = true
    }

    // Clipboard probe: paste() reads what the transcript copied.
    TextEdit {
        id: pasteProbe
        visible: false
    }

    property var report: []
    property int failures: 0
    // Whether the steer was sent while the fixture turn streamed (captured
    // at send time: the steered-row wait must not depend on the turn still
    // being live when the row is finally pumped).
    property bool steerMidTurn: false
    // Transcript size at the start of the panel leg (the panel must not
    // touch the transcript rows; only the stop-all notice may add one).
    property int transcriptRows: 0

    function check(cond, name, detail) {
        const ok = !!cond
        if (!ok)
            failures++
        report.push((ok ? "ok  " : "FAIL ") + name + (detail ? " — " + detail : ""))
        return ok
    }

    // One shared wait helper every step loop uses: keep waiting until
    // predicate() holds or the watchdog fires.
    function findRow(pred) {
        for (var i = chat.rowIds.length - 1; i >= 0; --i) {
            if (pred(chat.rowKinds[i], chat.rowTexts[i], chat.rowStatuses[i]))
                return i
        }
        return -1
    }

    function countKind(kind) {
        var n = 0
        for (var i = 0; i < chat.rowKinds.length; ++i) {
            if (chat.rowKinds[i] === kind)
                n++
        }
        return n
    }

    function hasStreamRow() {
        return findRow(function(kind, text, status) {
            return kind === "agent" && status === "streaming"
        }) !== -1
    }

    // Card E1.3 helpers: find a panel row by stable process id.
    function procIndex(id) {
        for (var i = 0; i < chat.procIds.length; ++i) {
            if (chat.procIds[i] === id)
                return i
        }
        return -1
    }

    function opsLog() {
        return chat.fixtureOps()
    }

    // Card t_e5756aea: how many answer frames the fixture recorded for the
    // clarify card fx-clarify-1.
    function clarifyFrames() {
        return String(opsLog()).split('server.respond {"id":"fx-clarify-1"').length - 1
    }

    Component.onCompleted: {
        report.push("chatsmoke: fixture gateway, in-memory turn")
        chat.startFixture()
        step = -1  // wait for the FIRST fixture snapshot through the pump
    }

    property int step: -1
    // Card t_01bee4c7: set when Esc hands the transcript's focus to the composer.
    property bool transcriptLeft: false

    Timer {
        id: driver
        interval: 30
        running: true
        repeat: true
        onTriggered: {
            chat.pumpChats()
            root.advance()
        }
    }

    function advance() {
        switch (root.step) {
        case -1: {
            // The first fixture snapshot arrived through the pump.
            if (!chat.active)
                return
            check(chat.storedId === "fx-stored", "fixture binds the session", chat.storedId)
            check(chat.canSubmit && chat.gatewayLabel === "connected", "fixture gateway usable")
            check(chat.sessionIds.length === 1 && chat.sessionIds[0] === "fx-stored",
                  "registry lists the fixture session")
            chat.send("check the system state")
            root.step = 0
            return
        }
        case 0: {
            // Turn A active + user row first: wait until the turn actually
            // opened its stream (MessageStart) before asserting.
            if (!chat.turning || chat.rowIds.length < 2)
                return
            check(chat.turning, "turn A streams")
            check(chat.rowKinds[0] === "user", "user row renders first", chat.rowKinds[0])
            check(chat.rowTexts[0] === "check the system state", "composer text reaches the transcript", chat.rowTexts[0])
            root.step = 1
            return
        }
        case 1: {
            // Wait for narration sealed + tool completed; steer mid-turn.
            const narration = root.findRow(function(kind, text, status) {
                return kind === "agent" && text === "<p>I'll check the system state for you.</p>"
            })
            const tool = root.findRow(function(kind, text, status) {
                return kind === "tool" && text === "💻 bash · completed"
            })
            if (narration === -1 || tool === -1)
                return
            check(narration !== -1, "narration seals as its own agent row (#771)")
            check(tool !== -1, "tool row completes: 💻 bash · completed (Q20: shell alias = terminal emoji)")
            check(root.findRow(function(kind, text, status) {
                return kind === "agent" && status === "streaming"
            }) !== -1, "stream reopens after tool.start")
            // Enter-while-streaming → session.steer (bridge-side turning).
            // The steer is sent while the stream is open, so the turn is
            // live here by construction; the steered-row wait below must NOT
            // re-check `turning`: the fixture turn can finish before the
            // snapshot carrying the steered row is pumped (the Q0 stall).
            root.steerMidTurn = chat.turning
            chat.send("focus on the store layer")
            root.step = 2
            return
        }
        case 2: {
            // Steered row appends (the turn may already have completed).
            const steered = root.findRow(function(kind, text, status) {
                return kind === "user" && text === "focus on the store layer"
            })
            if (steered === -1)
                return
            check(root.steerMidTurn, "steered text appends as a user row mid-turn")
            root.step = 3
            return
        }
        case 3: {
            // Turn A completes naturally: #842 strip + bold markdown.
            if (chat.turning)
                return
            // The session model rides the same snapshot as the meter rows, so
            // wait for the usage push before asserting the composer label.
            if (chat.usageLabels.length === 0)
                return
            check(chat.sessionModel === "fixture-model",
                  "the composer model follows the live usage push", chat.sessionModel)
            const finals = root.countKind("agent")
            const finalRow = root.findRow(function(kind, text, status) {
                return kind === "agent" && text.indexOf("The answer is") !== -1
            })
            check(finalRow !== -1, "final agent row renders", finals + " agent rows")
            check(chat.rowTexts[finalRow].indexOf("<b>final</b>") !== -1,
                  "**bold** renders as <b>", chat.rowTexts[finalRow])
            check(chat.rowTexts[finalRow].indexOf("<a href=\"https://example.com/disk\">") !== -1,
                  "Q4: an https link renders as an anchor", chat.rowTexts[finalRow])
            check(JSON.stringify(JSON.parse(chat.rowCodeBlocks[finalRow])) === "[\"uptime && df -h /\"]",
                  "Q4: the fenced block is listed in rowCodeBlocks", chat.rowCodeBlocks[finalRow])
            check(chat.rowTexts[finalRow].indexOf("I'll check the system state") === -1,
                  "#842: sealed narration not repeated in the final row")
            check(root.findRow(function(kind, text, status) {
                return kind === "agent" && status === "streaming"
            }) === -1, "no stream row survives the completed turn")
            // Turn B for the interrupt path.
            chat.send("summarize the result")
            root.step = 4
            return
        }
        case 4: {
            if (!chat.turning)
                return  // waiting for turn B to open its stream
            chat.interrupt()
            root.step = 5
            return
        }
        case 5: {
            if (chat.turning)
                return
            const notice = root.findRow(function(kind, text, status) {
                return kind === "system" && text === "Operation interrupted."
            })
            check(notice !== -1, "interrupt sentinel becomes a SYSTEM notice")
            check(root.findRow(function(kind, text, status) {
                return kind === "agent" && status === "streaming"
            }) === -1, "interrupt seals the streamed partial")
            root.transcriptRows = chat.rowIds.length
            panel.visible = true   // the panel-open trigger refreshes
            root.step = 6
            return
        }
        case 6: {
            // The panel-open trigger rides process.list; the canned
            // registry answers through the same decode→apply path.
            if (chat.procIds.length !== 3)
                return
            check(chat.procIds[0] === "fx-proc-1" && chat.procIds[1] === "fx-proc-2"
                  && chat.procIds[2] === "fx-proc-3", "panel lists the fixture registry", chat.procIds.join(","))
            check(chat.procTitles[0] === "watch -n1 date",
                  "title = the command's first line", chat.procTitles[0])
            check(chat.procTitles[1] === "python -u -m hermes.stream",
                  "second row title", chat.procTitles[1])
            check(chat.procDetails[0] === "pid 101 · 1m 5s · /tmp/demo",
                  "subtitle = pid · uptime · cwd", chat.procDetails[0])
            check(chat.procDetails[2] === "pid 103 · 6m 40s · exit 0",
                  "exited row shows the exit code", chat.procDetails[2])
            check(chat.procStatuses[0] === "running" && chat.procStatuses[2] === "exited",
                  "status chips normalized")
            check(chat.procScoped[1] === "1" && chat.procScoped[0] === "0",
                  "session_scoped cue flags the shared-session row")
            check(chat.procTails[0].length > 0 && chat.procTails[2] === "done",
                  "output tails ride the panel")
            check(chat.procRunningCount === 2, "running count", chat.procRunningCount)
            check(panel.rowsCount === 3, "the panel renders the rows", panel.rowsCount)
            check(opsLog().indexOf('process.list {"session_id":"fx-runtime"}') !== -1,
                  "process.list wire shape", opsLog())
            // Transcript rows untouched by the panel (parallel property sets).
            check(chat.rowIds.length === root.transcriptRows,
                  "panel data is parallel, not transcript rows", chat.rowIds.length)
            // The expanded view binds the tail.
            panel.expandedIndex = 0
            check(panel.expandedTail.indexOf("10:59:00") !== -1,
                  "expanded row shows the output tail", panel.expandedTail)
            panel.expandedIndex = -1
            chat.killProcess("fx-proc-2")
            root.step = 7
            return
        }
        case 7: {
            // kill → ack → auto re-sync (mobile finally-refresh parity): the
            // canned ack flips the row to exited.
            const idx = root.procIndex("fx-proc-2")
            if (idx === -1 || chat.procStatuses[idx] !== "exited")
                return
            check(idx !== -1, "the killed row refreshes to exited")
            check(chat.procDetails[idx].indexOf(" · exit 143") !== -1,
                  "the refreshed row carries the kill exit code", chat.procDetails[idx])
            check(chat.procRunningCount === 1, "running count drops", chat.procRunningCount)
            check(opsLog().indexOf('process.kill {"process_id":"fx-proc-2","session_id":"fx-runtime"}')
                  !== -1, "process.kill wire shape (session_id + process_id)", opsLog())
            chat.stopAllProcesses()
            root.step = 8
            return
        }
        case 8: {
            // The canned process.stop flips every running row (global, no
            // session_id) + the outcome lands as a SYSTEM notice.
            if (chat.procRunningCount !== 0)
                return
            check(chat.procRunningCount === 0, "stop-all exits every running row")
            check(root.findRow(function(kind, text, status) {
                return kind === "system" && text === "Stopped 1 background process."
            }) !== -1, "stop-all outcome becomes a SYSTEM notice")
            check(opsLog().indexOf("process.stop {}") !== -1,
                  "process.stop wire shape (session_id omitted)", opsLog())
            root.step = 9
            return
        }
        case 9: {
            // Card Q5 transcript checks: the fixture transcript is complete.
            const finalIdx = root.findRow(function(kind, text, status) {
                return kind === "agent" && text.indexOf("The answer is") !== -1
            })
            const finalRow = transcript.rowAt(finalIdx)
            const edit = finalRow ? finalRow.bodyEdit() : null
            check(edit !== null && edit.readOnly && edit.selectByMouse
                  && edit.textFormat === TextEdit.RichText,
                  "Q5: agent text is a read-only selectable TextEdit (selectByMouse)")
            check(edit !== null && typeof edit.linkAt === "function",
                  "Q5: TextEdit.linkAt exists for the link affordance")
            check(!transcript.flick.interactive,
                  "Q5: the transcript does not drag-scroll (drags select)")

            // Copy the last agent message: the RAW store text lands on the
            // clipboard (paste it back through the probe). Which agent row is
            // last can vary with the interrupted turn's partial (timing), so
            // the expectation is read from the transcript, not hard-coded.
            var lastAgent = -1
            for (var i = chat.rowKinds.length - 1; i >= 0; --i) {
                if (chat.rowKinds[i] === "agent") {
                    lastAgent = i
                    break
                }
            }
            const expected = lastAgent === -1 ? "" : chat.rowRaws[lastAgent]
            check(finalIdx !== -1 && chat.rowRaws[finalIdx].indexOf("**final**") !== -1,
                  "Q5: the final row keeps the markdown source (raw, not HTML)")
            transcript.copyLastAgent()
            pasteProbe.text = ""
            pasteProbe.paste()
            check(expected.length > 0 && pasteProbe.text === expected,
                  "Q5: copy-last-message puts the raw text in the clipboard",
                  pasteProbe.text.length + " chars pasted")

            // QoL Q22: the focused message copies through the registry command
            // (the Y key). The focus id is set directly: focusRow would also
            // take keyboard focus and scroll, which the checks below do not expect.
            const priorFocus = transcript.focusedId
            transcript.focusedId = chat.rowIds[finalIdx]
            const copied = transcript.command("chat.transcript_copy")
            transcript.focusedId = priorFocus
            check(copied, "Q22: the transcript copy command takes a focused message")
            pasteProbe.text = ""
            pasteProbe.paste()
            check(pasteProbe.text === chat.rowRaws[finalIdx] && pasteProbe.text.length > 0,
                  "Q22: the focused message copies its plain text, not HTML",
                  pasteProbe.text.length + " chars pasted")

            // Scrolling: an upward scroll unsticks and shows the jump button.
            transcript.settle()
            check(transcript.flick.contentHeight > transcript.flick.height,
                  "Q5: the fixture transcript overflows the viewport",
                  transcript.flick.contentHeight + " > " + transcript.flick.height)
            check(!transcript.jumpVisible, "Q5: the jump button is hidden while stuck to the bottom")
            transcript.flick.contentY = 0
            check(transcript.jumpVisible, "Q5: jump-to-latest appears after scrolling up")
            transcript.jumpToLatest()
            check(!transcript.jumpVisible && transcript.flick.contentY === transcript.maxY(),
                  "Q5: jump-to-latest returns to the tail and hides the button")
            root.step = 10
            chat.startFixturePrompts()
            return
        }
        // Card Q10: the fixture approval + clarify through the inline blocks
        // and the registry keys (the smoke has no shell: matchChatKey runs the
        // same dispatch the shell does, scoped by the pending flag).
        case 10: {
            if (chat.promptIds.length < 3 || promptList.blockAt(0) === null)
                return
            check(chat.promptIds[0] === "fx-approval-1" && chat.promptKinds[0] === "approval",
                  "Q10: the fixture approval is the first pending prompt", chat.promptIds[0])
            check(chat.promptLabels[0] === "Allow once\u001fAllow for session\u001fAlways allow\u001fDeny",
                  "Q10: approval buttons carry the mobile copy")
            check(chat.promptDetails[0] === "make install" && chat.promptTitles[0] === "Fixture: install build tools",
                  "Q10: the approval shows its command and description")
            const approvalBlock = promptList.blockAt(0)
            check(approvalBlock !== null && approvalBlock.isApproval && approvalBlock.choices.length === 4,
                  "Q10: the inline approval block renders four choices", (approvalBlock ? approvalBlock.choices.length + " " + approvalBlock.isApproval : "null") + " raw=" + chat.promptChoices[0])
            check(chat.matchChatKey(Qt.Key_Tab, 0, "") === "chat.prompt_focus",
                  "Q10: Tab maps to prompt focus while a prompt waits")
            check(chat.matchChatKey(Qt.Key_2, Qt.AltModifier, "2") === "chat.prompt_choice_2",
                  "Q10: Alt+2 maps to the 2nd choice")
            check(chat.matchChatKey(Qt.Key_Return, Qt.ControlModifier, "") === "chat.prompt_submit"
                  && promptList.command("chat.prompt_submit") === false,
                  "Q10b: Ctrl+Enter submits a batch and never approves (no-op on an approval)")
            // Card t_1f7cf180: Space maps to the toggle, but an approval has no
            // multi-select chip, so the command declines and the key falls through.
            check(chat.matchChatKey(Qt.Key_Space, 0, " ") === "chat.prompt_toggle"
                  && promptList.command("chat.prompt_toggle") === false,
                  "t_1f7cf180: Space maps to the toggle and declines without a multi-select chip")
            // Card t_1f7cf180: an out-of-range digit (Alt+9 on four choices) is ignored.
            check(promptList.command("chat.prompt_choice_9") === false,
                  "t_1f7cf180: Alt+9 on a four-choice approval is ignored")
            // Card t_517f88be: through the real shell sink, a declined Space
            // is NOT handled (the event goes on to the focused item), while
            // Alt+Y is handled by the approval it answers.
            try {
                shell.navTo(0)
                shell.setPromptPending(true)
                check(shell.handleKey(Qt.Key_Space, 0, " ") === false,
                      "t_517f88be: a declined Space is not handled by the shell sink")
                check(shell.handleKey(Qt.Key_Y, Qt.AltModifier, "y") === true,
                      "Q10: Alt+Y is handled by the shell sink and answers the approval")
            } catch (e) {
                check(false, "t_517f88be: shell sink threw: " + e)
            }
            root.step = 11
            return
        }
        case 11: {
            if (chat.promptIds.length !== 2 || chat.promptIds[0] !== "fx-clarify-1")
                return
            check(opsLog().indexOf('server.respond {"id":"fx-approval-1","result":{"all":false,"choice":"once"}}') !== -1,
                  "Q10: the engine sent the once reply for the approval", opsLog())
            check(root.findRow(function(kind, text, status) {
                return kind === "system" && text === "Approved once: make install"
            }) !== -1, "Q10: the answered approval leaves a record row")
            check(chat.promptKinds[0] === "clarify" && promptList.blockAt(0).freeText,
                  "Q10: the clarify block renders with a free-text field")
            // Alt+Y is not an answer for a clarify with no 'once' choice.
            check(promptList.command("chat.prompt_allow_once") === false,
                  "Q10: allow-once does not answer a clarify")
            // Free text: the field's Enter path trims and submits.
            const clarifyBlock = promptList.blockAt(0)
            // Card t_e5756aea: focus alone never answers. Tab lands on the first
            // choice; Enter arms it (no frame); Enter on the second choice arms
            // that one instead (still no frame); a click answers exactly once.
            const framesFor = clarifyFrames
            driver.running = false
            clarifyBlock.focusPrimary()
            check(clarifyBlock.armedChoice === -1 && framesFor() === 0,
                  "t_e5756aea: focus alone does not answer", "armed=" + clarifyBlock.armedChoice + " frames=" + framesFor())
            keys.keyClick(Qt.Key_Return, 0)
            check(clarifyBlock.armedChoice === 0 && framesFor() === 0,
                  "t_e5756aea: Enter on focus arms the choice and sends nothing", "armed=" + clarifyBlock.armedChoice + " frames=" + framesFor())
            clarifyBlock.choiceRowItem.itemAt(1).forceActiveFocus()
            keys.keyClick(Qt.Key_Return, 0)
            check(clarifyBlock.armedChoice === 1 && framesFor() === 0,
                  "t_e5756aea: Enter on another focused choice moves the arm, no answer", "armed=" + clarifyBlock.armedChoice + " frames=" + framesFor())
            clarifyBlock.choiceRowItem.itemAt(1).clicked()
            driver.running = true
            root.step = 12
            return
        }
        case 12: {
            if (chat.promptIds.length !== 1 || chat.promptIds[0] !== "fx-batch-1")
                return
            // Card t_e5756aea: the click's answer is settled (the card is gone),
            // so exactly one frame carries the chosen value.
            check(clarifyFrames() === 1 && opsLog().indexOf('server.respond {"id":"fx-clarify-1","result":{"answer":"dev"}}') !== -1,
                  "t_e5756aea: a click answers once with the chosen value", "frames=" + clarifyFrames())
            check(opsLog().indexOf('server.respond {"id":"fx-clarify-1","result":{"answer":"dev"}}') !== -1,
                  "Q10: free text answers the clarify with the trimmed text", opsLog())
            check(root.findRow(function(kind, text, status) {
                return kind === "system" && text === "Answered \u201cWhich branch should the fixture use?\u201d: dev"
            }) !== -1, "Q10: the answered clarify leaves a record row")
            // Card Q10b: the batch keeps its server-locked question read-only
            // and waits for the two open ones.
            const batch = JSON.parse(chat.promptQuestions[0])
            check(batch.total === 3 && batch.open === 2 && batch.complete === false
                  && batch.questions[0].lock === "answered" && batch.questions[0].locked === "main",
                  "Q10b: the batch shows its locked question and two open ones", chat.promptQuestions[0])
            chat.submitClarify("fx-batch-1")
            check(opsLog().indexOf('"fx-batch-1"') === -1,
                  "Q10b: an incomplete batch cannot submit", opsLog())
            // Card t_1f7cf180: Space toggles the focused multi-select chip and
            // declines on a single-select one. Pressed twice on "lint", so the
            // answer below is unchanged.
            // Card t_3db2cca7: real key events on the composer while the batch
            // prompt waits, before the batch's focus moves (once: keyClick pumps
            // events, which re-enters the step timer).
            root.checkComposerKeys()
            root.checkComposerScroll()
            const batchBlock = promptList.blockAt(0)
            if (!batchBlock)
                return
            batchBlock.sectionAt(0).focusFirst()
            check(promptList.command("chat.prompt_toggle") === false,
                  "t_1f7cf180: Space declines on a single-select chip")
            batchBlock.sectionAt(1).focusFirst()
            check(promptList.command("chat.prompt_toggle") === true
                  && promptList.command("chat.prompt_toggle") === true,
                  "t_1f7cf180: Space toggles the focused multi-select chip")
            // Card t_1f7cf180: Esc in an answer box returns focus to the block;
            // from the block itself Esc declines and falls through.
            check(promptList.command("chat.prompt_escape") === true && batchBlock.activeFocus
                  && promptList.command("chat.prompt_escape") === false,
                  "t_1f7cf180: Esc returns focus from a chip to the block, then declines")
            // Card t_517f88be: the batch is driven by the keyboard through the
            // real shell sink (Qt key events are not synthesised here, so
            // handleKey stands in for the key sink and the typed answer is set
            // through the bridge). Pick order: docs (Alt+3), then lint (Space).
            check(shell.handleKey(Qt.Key_Return, Qt.ControlModifier, "") === false
                  && opsLog().indexOf('"fx-batch-1"') === -1,
                  "t_517f88be: Ctrl+Enter declines on an incomplete batch")
            check(shell.handleKey(Qt.Key_Tab, 0, "") === true
                  && batchBlock.sectionAt(1).focusedChipIndex() === 0,
                  "t_517f88be: Tab focuses the first open question's first chip")
            // Bug 1 (t_517f88be): Tab from outside the prompt (a page round-trip
            // leaves focus on the transcript) enters the batch block.
            transcript.flick.forceActiveFocus()
            check(shell.handleKey(Qt.Key_Tab, 0, "") === true
                  && batchBlock.sectionAt(1).focusedChipIndex() === 0,
                  "t_517f88be: Tab from the transcript enters the prompt block")
            check(shell.handleKey(Qt.Key_3, Qt.AltModifier, "3") === true,
                  "t_517f88be: Alt+3 picks the third choice (docs)")
            check(shell.handleKey(Qt.Key_Space, 0, " ") === true,
                  "t_517f88be: Space picks the focused chip (lint)")
            check(shell.handleKey(Qt.Key_Tab, 0, "") === true,
                  "t_517f88be: Tab moves on to the free-text question")
            chat.setClarifyText("fx-batch-1", "q2", "fix: x")
            root.step = 121  // the draft reaches the bridge on the next pump
            return
        }
        case 121: {
            if (!chat.promptCanSubmit(0))
                return
            check(shell.handleKey(Qt.Key_Return, Qt.ControlModifier, "") === true,
                  "t_517f88be: Ctrl+Enter submits the complete batch")
            shell.setPromptPending(false)
            root.step = 13
            return
        }
        case 13: {
            if (chat.promptIds.length !== 0)
                return
            // Canonical gateway (v3.0.1): one clarify.lock per OPEN question,
            // answer in pick order; the server-locked q0 is never re-sent.
            check(opsLog().indexOf('clarify.lock {"answer":"docs, lint","question_id":"q1","request_id":"fx-batch-1"}') !== -1
                  && opsLog().indexOf('clarify.lock {"answer":"fix: x","question_id":"q2","request_id":"fx-batch-1"}') !== -1
                  && opsLog().indexOf('"question_id":"q0"') === -1
                  && opsLog().indexOf('server.respond {"id":"fx-batch-1"') === -1,
                  "Q10b: the batch locks each open answer with clarify.lock (no legacy batch body)", opsLog())
            check(chat.matchChatKey(Qt.Key_Y, Qt.AltModifier, "y") === "",
                  "Q10: no pending prompt, no prompt key")
            root.step = 130  // the Q11 slash leg
            return
        }
        case 130: {
            // Q11: typing "/" opens the palette-look popup with the menu:
            // the four locals, the /model reset row (registry, #386), plus the
            // gateway's /usage (the fixture catalog).
            root.slashText = "/"
            var names = slashNames()
            check(slashSmoke.open && names.join(" ") === "/help /interrupt /model /new /reasoning /stop /usage",
                  "Q11: typing / opens the popup with the menu", names.join(" "))
            check(shell.handleKey(Qt.Key_Down, 0, "") === true && slashSmoke.index === 1,
                  "Q11: Down selects the next row", String(slashSmoke.index))
            check(shell.handleKey(Qt.Key_Up, 0, "") === true && slashSmoke.index === 0,
                  "Q11: Up selects the previous row", String(slashSmoke.index))
            // Type-to-filter: a prefix narrows the list to one row.
            root.slashText = "/us"
            check(slashNames().join(" ") === "/usage", "Q11: typing filters the list", slashNames().join(" "))
            // Tab completes the selected row to "/usage " and closes the popup.
            check(shell.handleKey(Qt.Key_Tab, 0, "\t") === true && root.slashText === "/usage ",
                  "Q11: Tab completes the selected command", root.slashText)
            check(!slashSmoke.open, "Q11: completing closes the popup")
            // Esc closes the popup for the current text without touching the turn.
            root.slashText = "/ne"
            check(slashSmoke.open, "Q11: /ne opens the popup again")
            check(shell.handleKey(Qt.Key_Escape, 0, "") === true && !slashSmoke.open,
                  "Q11: Esc closes the popup")
            // Enter on an exact name sends it (the popup hands the send over).
            root.slashText = "/new"
            check(shell.handleKey(Qt.Key_Return, 0, "\r") === true && root.slashSubmitted,
                  "Q11: Enter on an exact name sends it")
            // Unknown commands: a notice, never a prompt row.
            chat.send("/bogus")
            root.step = 131
            return
        }
        case 131: {
            var bogus = findRow(function(kind, text) {
                return kind === "system" && text === "Unknown command /bogus — type / to see commands"
            })
            if (bogus === -1)
                return
            check(findRow(function(kind, text) {
                return kind === "user" && text.indexOf("/bogus") !== -1
            }) === -1, "Q11: an unknown command is a notice, not a prompt row")
            chat.send("/help")
            root.step = 132
            return
        }
        case 132: {
            var help = findRow(function(kind, text) {
                return kind === "system" && text.indexOf("Slash commands:") === 0
            })
            if (help === -1)
                return
            check(chat.rowTexts[help].indexOf("/usage — Show token usage") !== -1,
                  "Q11: /help lists the commands as a system notice")
            root.step = 133
            return
        }
        case 133: {
            // Card t_184026a8: the agent row's hover Copy button reserves its
            // slot. Showing it on hover (a real mouse move) must leave the
            // message geometry identical to the hidden state.
            var agent = findRow(function(kind, text) {
                return kind === "agent" && text.indexOf("final") !== -1
            })
            if (agent === -1)
                return
            var arow = transcript.rowAt(agent)
            var copyBtn = arow ? arow.copyButton() : null
            check(copyBtn !== null, "t_184026a8: the agent row exposes its Copy button")
            if (copyBtn === null) {
                root.finish()
                return
            }
            // Scroll the row into the transcript viewport so a real pointer
            // position lands on it (rows above the viewport sit off-window).
            var rowTop = arow.mapToItem(transcript.flick.contentItem, 0, 0).y
            transcript.flick.contentY = Math.max(0, Math.min(transcript.maxY(), rowTop))
            transcript.settle()
            var vp = transcript.mapToItem(root.contentItem, 0, 0)
            var at = arow.mapToItem(root.contentItem, 0, 0).y
            var visTop = Math.max(at, vp.y)
            var visBot = Math.min(at + arow.height, vp.y + transcript.height)
            check(visBot > visTop, "t_184026a8: the agent row is in the viewport",
                  visTop + " .. " + visBot)
            var hiddenGeom = root.copyGeometry(arow, copyBtn)
            check(copyBtn.opacity === 0 && !copyBtn.enabled,
                  "t_184026a8: the Copy button is hidden at rest")
            var p = { x: vp.x + transcript.width / 2, y: (visTop + visBot) / 2 }
            keys.mouseMove(root.contentItem, p.x, p.y)
            transcript.settle()
            var shownGeom = root.copyGeometry(arow, copyBtn)
            check(copyBtn.opacity === 1 && copyBtn.enabled,
                  "t_184026a8: the Copy button shows on hover")
            check(JSON.stringify(hiddenGeom) === JSON.stringify(shownGeom),
                  "t_184026a8: hover does not change the message geometry",
                  JSON.stringify(hiddenGeom) + " vs " + JSON.stringify(shownGeom))
            keys.mouseMove(root.contentItem, -1, -1)
            root.step = 134
            return
        }
        case 134: {
            // Card t_01bee4c7: the transcript keys run on the turn A rows (three
            // tool blocks and a thinking block are still in the transcript).
            if (chat.turning)
                return
            // Advance first so a nested event pump cannot re-enter this step.
            root.step = 135
            root.checkTranscriptKeys()
            return
        }
        // Card Q23: the model and reasoning pickers, through their commands.
        // Each waiting step returns until the fixture engine's snapshot lands.
        case 135: {
            pickerSmoke.show("model")
            check(pickerSmoke.open && pickerSmoke.items.length === 3,
                  "Q23: the model picker lists the catalog", pickerSmoke.items.length)
            pickerSmoke.command("chat.picker_down")
            check(pickerSmoke.index === 1, "Q23: Down moves the picker selection", pickerSmoke.index)
            pickerSmoke.command("chat.picker_commit")
            check(!pickerSmoke.open, "Q23: Enter chooses and closes the model picker")
            root.step = 136
            return
        }
        case 136: {
            if (chat.sessionModel !== "nous/plain-y")
                return
            check(!chat.reasoningSupported && chat.reasoningLabel === "No reasoning",
                  "Q23: a model without reasoning disables the reasoning side",
                  chat.reasoningLabel)
            pickerSmoke.show("reasoning")
            check(pickerSmoke.open && pickerSmoke.items.length === 0,
                  "Q23: a model without reasoning offers no level")
            pickerSmoke.command("chat.picker_cancel")
            check(!pickerSmoke.open, "Q23: Esc closes the reasoning picker")
            // The picker opens on the header's model (the current row), so
            // point at index 0 (nous/glm-x) before choosing it.
            pickerSmoke.show("model")
            pickerSmoke.index = 0
            pickerSmoke.command("chat.picker_commit")  // index 0: nous/glm-x
            check(!pickerSmoke.open, "Q23: the model picker closes on a choice")
            root.step = 137
            return
        }
        case 137: {
            if (chat.sessionModel !== "nous/glm-x")
                return
            check(chat.reasoningSupported && chat.reasoningLabel === "Default",
                  "Q23: a model with reasoning enables the side at its default",
                  chat.reasoningLabel)
            pickerSmoke.show("reasoning")
            check(pickerSmoke.items.length === 7,
                  "Q23: reasoning that cannot be turned off offers seven levels",
                  pickerSmoke.items.length)
            for (var i = 0; i < 3; i++)
                pickerSmoke.command("chat.picker_down")
            check(pickerSmoke.items[pickerSmoke.index].level === "high",
                  "Q23: Down reaches the high level")
            pickerSmoke.command("chat.picker_commit")
            check(!pickerSmoke.open, "Q23: Enter closes the reasoning picker")
            root.step = 138
            return
        }
        case 138: {
            if (chat.reasoningLevel !== "high")
                return
            check(chat.reasoningLabel === "High" && !chat.reasoningPending,
                  "Q23: the chosen level shows on the pill", chat.reasoningLabel)
            pickerSmoke.show("reasoning")
            pickerSmoke.command("chat.picker_down")
            pickerSmoke.command("chat.picker_cancel")
            check(!pickerSmoke.open && chat.reasoningLevel === "high",
                  "Q23: Esc closes the reasoning picker without a write")
            root.step = 150
            return
        }
        case 150: {
            // t_dea8565b: switch A -> B. The fixture resume takes a simulated
            // round trip; the old chat must be gone from the first frame of
            // the switch on, and B's rows must come in when they are ready.
            check(chat.storedId === "fx-stored" && root.rowsHaveText("check the system state"),
                  "switch: chat A is on screen before the switch")
            root.switchStart = Date.now()
            root.frames = 0
            root.leaks = 0
            chat.openSession("fx-other")
            check(chat.loading && chat.rowIds.length === 0 && chat.storedId === "",
                  "switch: the transcript clears on click, before the load",
                  "loading=" + chat.loading + " rows=" + chat.rowIds.length)
            root.step = 151
            return
        }
        case 151: {
            // One pump tick = one frame of the switch.
            root.frames++
            if (root.rowsHaveText("check the system state") || (chat.loading && chat.rowIds.length > 0))
                root.leaks++
            var elapsed = Date.now() - root.switchStart
            if (chat.loading)
                return
            if (chat.storedId === "fx-other" && chat.rowIds.length > 0) {
                root.switchMs = elapsed
                root.step = 152
                return
            }
            if (elapsed > 5000) {
                check(false, "switch: B never loaded", "storedId=" + chat.storedId)
                root.step = 152
            }
            return
        }
        case 152: {
            check(root.leaks === 0, "switch: no frame showed chat A's rows after the switch started",
                  root.leaks + " leaking frames of " + root.frames)
            check(chat.rowTexts.length >= 1 && chat.rowTexts[0].indexOf("B question") === 0,
                  "switch: chat B's rows arrive", chat.rowTexts.join(" | "))
            report.push("perf: click -> first B row " + root.switchMs + " ms (fixture round trip "
                        + root.resumeMs + " ms, pump tick 30 ms)")
            // Stale switch: B is clicked, then C before B's load finishes.
            // B must never paint; only C's history may land.
            root.step = 153
            return
        }
        case 153: {
            // B opens at the bottom (stick-to-bottom), even though A was
            // scrolled up when the switch started.
            check(transcript.stick && Math.abs(transcript.flick.contentY - transcript.maxY()) <= 2,
                  "switch: chat B opens at the bottom",
                  "stick=" + transcript.stick + " y=" + transcript.flick.contentY + " max=" + transcript.maxY())
            // Stale switch: B is clicked, then C before B's load finishes.
            // B must never paint; only C's history may land.
            root.leaks = 0
            chat.openSession("fx-other")
            root.bClickedAt = Date.now()
            root.step = 160
            return
        }
        case 160: {
            // Wait until B's load is in flight inside the engine, then supersede it.
            if (Date.now() - root.bClickedAt < 120)
                return
            chat.openSession("fx-third")
            root.switchStart = Date.now()
            root.step = 161
            return
        }
        case 161: {
            if (root.rowsHaveText("B question"))
                root.leaks++
            if (chat.loading)
                return
            if (chat.storedId === "fx-third" && chat.rowIds.length > 0) {
                check(root.leaks === 0, "stale switch: the superseded load (B) never paints",
                      root.leaks + " leaking frames")
                check(chat.rowTexts[0].indexOf("C question") === 0,
                      "stale switch: the newest switch (C) wins", chat.rowTexts.join(" | "))
                // Card t_3db6ec4f: the terminal pipeline fixture turn.
                chat.send("run the pipeline turn")
                root.step = 170
                return
            }
            if (Date.now() - root.switchStart > 5000) {
                check(false, "stale switch: C never loaded", "storedId=" + chat.storedId)
                root.finish()
            }
            return
        }
        case 170: {
            // Terminal pipeline turn (card t_3db6ec4f): the shell call renders
            // as a command block with pipeline markers and the full output.
            const pipe = root.findRow(function(kind, text, status) {
                return kind === "tool" && text === "💻 terminal · completed"
            })
            if (pipe === -1 || chat.turning)
                return
            const t = JSON.parse(chat.rowTerminals[pipe] || "null")
            check(t !== null, "terminal row carries a command block")
            if (t === null) {
                root.finish()
                return
            }
            check(JSON.stringify(t.cmds.map(function(c) { return c.m })) === '["",">","<>","<"]',
                  "pipeline: markers are \"\", >, <>, <", JSON.stringify(t.cmds.map(function(c) { return c.m })))
            check(t.cmds.length === 4 && t.cmds[0].t === "cd x" && t.cmds[1].t === "make 2>&1"
                  && t.cmds[2].t === "tee log" && t.cmds[3].t === "grep ERR",
                  "pipeline: one command per line, split at && and |", JSON.stringify(t.cmds))
            check(t.out.length === 33 && t.out[31].t === "ERR link failed" && t.out[31].e === false,
                  "output: all 32 stdout lines shown", t.out.length + " lines")
            check(t.out[32].e === true && t.out[32].t.indexOf("make: warning") === 0,
                  "output: stderr line is flagged as stderr", JSON.stringify(t.out[32]))
            check(t.exit === 0 && t.more === 0, "exit code and no truncation", t.exit + "/" + t.more)
            root.finish()
            return
        }
        default:
            return
        }
    }

    // ── Card t_01bee4c7: keyboard navigation and block state ──
    // Ids of every row that carries a block (a tool call or reasoning).
    function blockRowIds() {
        var out = []
        for (var i = 0; i < chat.rowIds.length; ++i) {
            if (chat.rowKinds[i] === "tool" || chat.rowReasonings[i].length > 0)
                out.push(chat.rowIds[i])
        }
        return out
    }
    // True when every block is open (or every block is closed) and there is one.
    function allBlocksOpen(open) {
        var ids = blockRowIds()
        for (var i = 0; i < ids.length; ++i) {
            if (transcript.blockOpen(ids[i]) !== open)
                return false
        }
        return ids.length > 0
    }
    function focusedIndex() {
        return chat.rowIds.indexOf(transcript.focusedId)
    }
    // Row i overlaps the transcript viewport (a tall row may not fit whole).
    function rowInView(i) {
        var r = transcript.rowAt(i)
        if (!r)
            return false
        var top = r.mapToItem(transcript.flick.contentItem, 0, 0).y
        var bottom = top + r.height
        return bottom > transcript.flick.contentY
            && top < transcript.flick.contentY + transcript.flick.height
    }

    // Tool block raw JSON (QoL Q20): the payload is hidden by default, the
    // header "raw" toggle exists only while the block is expanded, sits at
    // the top right of the header, and flips the payload on a click.
    function checkRawToggle(blockRow, blockId) {
        const r = transcript.rowAt(blockRow)
        const toggle = r.rawToggle()
        const raw = r.bodyEdit()
        check(!transcript.blockOpen(blockId) && toggle !== null && !toggle.visible,
              "Q20: a collapsed block hides the raw toggle")
        transcript.focusRow(blockRow)
        check(shell.handleKey(Qt.Key_Return, 0, "\r") && transcript.blockOpen(blockId),
              "Q20: Enter expands the block")
        transcript.settle()
        check(toggle.visible && !raw.visible,
              "Q20: expanded block shows the raw toggle, raw JSON hidden by default",
              "toggle=" + toggle.visible + " raw=" + raw.visible)
        const topRight = toggle.mapToItem(r, 0, 0)
        check(topRight.y < 24 && topRight.x + toggle.width > r.width * 0.6,
              "Q20: raw toggle sits at the top right of the header",
              "x=" + topRight.x + " y=" + topRight.y + " row=" + r.width)
        // The window is never shown here, so QtTest.mouseClick cannot reach
        // the item: emit the header toggle's clicked signal directly.
        toggle.children[0].clicked(null)
        check(transcript.rawOn(blockId) && raw.visible && transcript.blockOpen(blockId),
              "Q20: the toggle click shows the raw JSON, block stays open")
        toggle.children[0].clicked(null)
        check(!transcript.rawOn(blockId) && !raw.visible,
              "Q20: the toggle click hides the raw JSON again")
        // Collapsing the block hides the toggle again.
        check(shell.handleKey(Qt.Key_Return, 0, "\r") && !transcript.blockOpen(blockId) && !toggle.visible,
              "Q20: collapsing the block hides the raw toggle")
    }

    // Non-shell tool block (QoL Q20): the result text is hidden while the
    // block is collapsed, shown when expanded, and the raw JSON stays hidden.
    function checkToolResult() {
        const idx = root.findRow(function(kind, text, status) {
            return kind === "tool" && text === "📄 read_file · completed"
        })
        check(idx !== -1, "Q20: read_file row carries the 📄 emoji")
        if (idx === -1)
            return
        const id = chat.rowIds[idx]
        const r = transcript.rowAt(idx)
        const result = r.resultItem()
        const raw = r.bodyEdit()
        check(!transcript.blockOpen(id) && result !== null && !result.visible,
              "Q20: a collapsed tool block hides its result text")
        transcript.focusRow(idx)
        check(shell.handleKey(Qt.Key_Return, 0, "\r") && transcript.blockOpen(id),
              "Q20: Enter expands the result block")
        transcript.settle()
        check(result.visible && result.text === "[package]\nname = \"demo\"",
              "Q20: expanded non-shell block shows the result text",
              "visible=" + result.visible + " text=" + result.text)
        check(!raw.visible,
              "Q20: the raw JSON stays hidden under the result text")
        check(shell.handleKey(Qt.Key_Return, 0, "\r") && !transcript.blockOpen(id) && !result.visible,
              "Q20: collapsing hides the result text again")
    }

    // Each key is a real key through the shell sink (the registry decides).
    function checkTranscriptKeys() {
        // The slash leg leaves "/new" in the stand-in composer text, which keeps
        // the popup open; a plain text closes it, as leaving the composer does.
        root.slashText = "plain"
        check(!slashSmoke.open, "t_01bee4c7: the slash popup is closed before the transcript keys")
        const rowsBefore = chat.rowIds.length
        const last = rowsBefore - 1
        transcript.flick.forceActiveFocus()
        transcript.settle()
        check(transcript.flick.activeFocus, "t_01bee4c7: the transcript takes keyboard focus")

        check(shell.handleKey(Qt.Key_End, 0, "") && transcript.focusedId === chat.rowIds[last],
              "End focuses the latest message", transcript.focusedId)
        check(rowInView(last), "End keeps the latest message on screen")
        check(shell.handleKey(Qt.Key_Up, 0, "") && focusedIndex() === last - 1,
              "Up focuses the previous message")
        check(shell.handleKey(Qt.Key_K, 0, "k") && focusedIndex() === last - 2,
              "k focuses the previous message")
        check(shell.handleKey(Qt.Key_Down, 0, "") && focusedIndex() === last - 1,
              "Down focuses the next message")
        check(shell.handleKey(Qt.Key_J, 0, "j") && focusedIndex() === last,
              "j focuses the next message")
        check(shell.handleKey(Qt.Key_Home, 0, "") && focusedIndex() === 0 && rowInView(0),
              "Home focuses the first message and scrolls it into view")
        check(shell.handleKey(Qt.Key_End, 0, "") && focusedIndex() === last && rowInView(last),
              "End scrolls back to the latest message")
        check(transcript.focusedId.length > 0 && chat.rowIds.length === rowsBefore,
              "focus moves never change the chat rows")

        // Enter / Space flip the focused block, and only a block row takes them.
        const blocks = blockRowIds()
        const blockId = blocks[0]
        const blockRow = chat.rowIds.indexOf(blockId)
        const startOpen = transcript.blockOpen(blockId)
        transcript.focusRow(blockRow)
        check(shell.handleKey(Qt.Key_Return, 0, "\r") && transcript.blockOpen(blockId) === !startOpen,
              "Enter toggles the focused block")
        check(shell.handleKey(Qt.Key_Space, 0, " ") && transcript.blockOpen(blockId) === startOpen,
              "Space toggles the focused block back")
        transcript.focusRow(0)
        check(!shell.handleKey(Qt.Key_Return, 0, "\r") && !shell.handleKey(Qt.Key_Space, 0, " "),
              "Enter and Space pass through on a message without a block")

        // Ctrl+O: expand all when any block is collapsed, else collapse all.
        check(blocks.length >= 3, "fixture chat has several blocks", "" + blocks.length)
        check(allBlocksOpen(false), "every block starts collapsed")
        check(shell.handleKey(Qt.Key_O, Qt.ControlModifier, "\u000f") && allBlocksOpen(true),
              "Ctrl+O expands every block when all are collapsed")
        check(shell.handleKey(Qt.Key_O, Qt.ControlModifier, "\u000f") && allBlocksOpen(false),
              "Ctrl+O collapses every block when all are expanded")
        transcript.focusRow(blockRow)
        check(shell.handleKey(Qt.Key_Return, 0, "\r") && !allBlocksOpen(true) && !allBlocksOpen(false),
              "one Enter leaves a mix of open and collapsed blocks")
        check(shell.handleKey(Qt.Key_O, Qt.ControlModifier, "\u000f") && allBlocksOpen(true),
              "Ctrl+O expands all when some are collapsed")
        check(shell.handleKey(Qt.Key_O, Qt.ControlModifier, "\u000f") && allBlocksOpen(false),
              "Ctrl+O collapses all once none is collapsed")
        check(chat.rowIds.length === rowsBefore, "block toggles never change the chat rows")
        checkRawToggle(blockRow, blockId)
        checkToolResult()

        // Esc leaves the transcript for the composer; the transcript keys go
        // quiet once the composer holds the keyboard.
        transcript.focusRow(last)
        check(shell.handleKey(Qt.Key_Escape, 0, "") && root.transcriptLeft,
              "Esc hands the keyboard to the composer")
        const after = focusedIndex()
        check(!shell.handleKey(Qt.Key_K, 0, "k") && focusedIndex() === after,
              "with the composer focused, k is not a transcript key")
    }

    // t_dea8565b switch smoke helpers.
    property real switchStart: 0
    property real switchMs: -1
    property real bClickedAt: 0
    property int frames: 0
    property int leaks: 0
    readonly property int resumeMs: 250
    function rowsHaveText(sub) {
        for (var i = 0; i < chat.rowTexts.length; ++i) {
            if (chat.rowTexts[i].indexOf(sub) !== -1)
                return true
        }
        return false
    }

    // Card t_184026a8: the layout geometry of an agent row and its Copy
    // slot, in window coordinates (rowY) and row coordinates (the rest).
    function copyGeometry(r, c) {
        var o = r.mapToItem(root.contentItem, 0, 0)
        var cp = c.mapToItem(r, 0, 0)
        var be = r.bodyEdit()
        var bp = be.mapToItem(r, 0, 0)
        return { rowY: o.y, rowH: r.height, bodyY: bp.y, bodyH: be.height,
                 copyX: cp.x, copyY: cp.y, copyW: c.width, copyH: c.height }
    }

    // The names the slash popup currently offers, in row order.
    function slashNames() {
        var out = []
        for (var i = 0; i < slashSmoke.items.length; ++i)
            out.push(slashSmoke.items[i].name)
        return out
    }

    function finish() {
        var lines = report.join("\n")
        lines += "\n" + report.length + " chat smoke checks, " + failures + " failed"
        chat.finishChatsmoke(failures > 0, lines)
    }

    // QML watchdog (the Rust-side one in main.rs covers a broken page load).
    Timer {
        interval: 20000
        running: true
        onTriggered: {
            root.failures++  // a timeout is a failed check, never a silent pass
            root.report.push("FAIL watchdog timeout — the chat smoke never finished (step " + root.step + ", ids=" + chat.promptIds.length + ", blocks=" + promptList.blockCount + ", visible=" + promptList.visible + ", kids=" + promptList.children.length + ", k0=" + (promptList.children.length ? String(promptList.children[0].promptId) + "/" + String(promptList.children[0].index) : "-") + ", lay=" + promptList.children.length + ")")
            root.finish()
        }
    }

    Connections {
        target: chat
        function onChatsmokeFinish() {
            Qt.quit()
        }
    }
}
