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

import com.m57.rustyhermes 1.0

ApplicationWindow {
    id: root
    width: 960
    height: 640
    visible: false
    color: Theme.colorBackground

    Chat {
        id: chat
    }

    property var report: []
    property int failures: 0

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

    Component.onCompleted: {
        report.push("chatsmoke: fixture gateway, in-memory turn")
        chat.startFixture()
        step = -1  // wait for the FIRST fixture snapshot through the pump
    }

    property int step: -1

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
                return kind === "tool" && text === "bash · completed"
            })
            if (narration === -1 || tool === -1)
                return
            check(narration !== -1, "narration seals as its own agent row (#771)")
            check(tool !== -1, "tool row completes: bash · completed")
            check(root.findRow(function(kind, text, status) {
                return kind === "agent" && status === "streaming"
            }) !== -1, "stream reopens after tool.start")
            // Enter-while-streaming → session.steer (bridge-side turning).
            chat.send("focus on the store layer")
            root.step = 2
            return
        }
        case 2: {
            // Steered row must be appended WHILE the turn still streams.
            const steered = root.findRow(function(kind, text, status) {
                return kind === "user" && text === "focus on the store layer"
            })
            if (!chat.turning || steered === -1)
                return
            check(true, "steered text appends as a user row mid-turn")
            root.step = 3
            return
        }
        case 3: {
            // Turn A completes naturally: #842 strip + bold markdown.
            if (chat.turning)
                return
            const finals = root.countKind("agent")
            const finalRow = root.findRow(function(kind, text, status) {
                return kind === "agent" && text.indexOf("The answer is") !== -1
            })
            check(finalRow !== -1, "final agent row renders", finals + " agent rows")
            check(chat.rowTexts[finalRow].indexOf("<b>final</b>") !== -1,
                  "**bold** renders as <b>", chat.rowTexts[finalRow])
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
            root.step = 6
            root.finish()
            return
        }
        default:
            return
        }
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
            root.report.push("FAIL watchdog timeout — the chat smoke never finished (step " + root.step + ")")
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