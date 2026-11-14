// Card E1.2 sessions smoke driver (`--sessionsmoke`): the offscreen
// pipeline smoke — the REAL Sessions + Chat bridges against the IN-MEMORY
// fixture gateways (no sockets, no stores). Mirrors T8's ChatSmoke.qml
// discipline: a Timer pumps both bridges and advances a step machine; every
// check appends to the report; the verdict rides
// sessions.finishSessionsmoke → sessionsmokeFinish → Qt.quit(), and
// main.rs consumes the SESSIONSMOKE_* statics. This root is loaded
// INSTEAD of main.qml (no shell, no App — the fixture is self-contained).
//
// What the canned flow asserts (fixture rows + pushes + reducer semantics):
// rows render from a fixture snapshot with the STORED ids (the chat resume
// key), the parallel row arrays (counts/ages/sources), search filters
// deterministically (token-AND over title+preview), the canned
// `sessions.changed` push relists SILENTLY (filter state kept,
// refresh_seq bump observable), the live-status chips land from the canned
// active-list snapshot, and the OPEN handoff runs the Chat bridge's
// EXISTING openSession invokable with the row's STORED id (a no-profile
// chat engine surfaces its typed error — the handoff demonstrably reached
// the chat resume wire with the stored id). The page's click Binds this
// same one-line expression; offscreen cannot synthesize the mouse click
// itself (asserted at bridge level only, ChatSmoke precedent).
import QtQuick
import QtQuick.Controls

import click.mmb2.hermarchy 1.0

ApplicationWindow {
    id: root
    width: 960
    height: 640
    visible: false
    color: Theme.colorBackground

    Chat {
        id: chat
    }

    Sessions {
        id: sessions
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

    function rowIndexOf(pred) {
        for (var i = sessions.rowIds.length - 1; 0 <= i; --i) {
            if (pred(i))
                return i
        }
        return -1
    }

    function chipOf(id) {
        const idx = sessions.rowIds.indexOf(id)
        return idx === -1 ? "" : sessions.rowChips[idx]
    }

    Component.onCompleted: {
        report.push("sessionsmoke: fixture list + canned pushes, in-memory")
        sessions.startSessionsmoke()
        step = -1  // wait for the FIRST fixture snapshot through the pump
    }

    property int step: -1

    Timer {
        id: driver
        interval: 30
        running: true
        repeat: true
        onTriggered: {
            sessions.pumpSessions()
            chat.pumpChats()
            root.advance()
        }
    }

    function advance() {
        switch (root.step) {
        case -1: {
            // The first fixture snapshot arrived through the pump.
            if (sessions.rowIds.length !== 3)
                return
            check(sessions.gatewayLabel === "connected", "fixture gateway usable")
            check(sessions.refreshSeq >= 1, "first list refresh counted",
                  sessions.refreshSeq)
            // STORED ids in the rows (the open handoff's resume key).
            check(sessions.rowIds.join(",") === "fx-store-alpha-1,fx-store-beta-2,fx-store-gamma-3",
                  "rows carry the STORED session ids", sessions.rowIds.join(","))
            check(sessions.rowTitles.join(",") === "Check the store layer,Beta migration,Bot room runs",
                  "row titles render from the fixture snapshot",
                  sessions.rowTitles.join(","))
            check(sessions.rowCounts.join(",") === "12 messages,1 message,3 messages",
                  "message-count labels render", sessions.rowCounts.join(","))
            check(sessions.rowSources.join(",") === "Desktop,TUI,Bot room",
                  "source labels render (sourceLabel map)",
                  sessions.rowSources.join(","))
            check(sessions.rowAges[0] === "5m" && sessions.rowAges[1] === "1h"
                  && sessions.rowAges[2] === "1d",
                  "ages render (SessionAge buckets)", sessions.rowAges.join(","))
            check(!sessions.hasMore, "no paging affordance below the 50 window")
            root.step = 0
            return
        }
        case 0: {
            // Deterministic search: one token narrows, then restores.
            sessions.setSearch("store")
            root.step = 1
            return
        }
        case 1: {
            if (sessions.rowIds.length !== 1)
                return
            check(sessions.rowIds[0] === "fx-store-alpha-1", "one-token filter hits row A",
                  sessions.rowIds.join(","))
            check(sessions.searchQuery === "store", "the bridge mirrors the query",
                  sessions.searchQuery)
            sessions.setSearch("bot session")
            root.step = 2
            return
        }
        case 2: {
            if (sessions.rowIds.length !== 1)
                return
            check(sessions.rowIds[0] === "fx-store-gamma-3",
                  "token-AND matches over title+preview", sessions.rowIds.join(","))
            sessions.setSearch("bot layer")
            root.step = 3
            return
        }
        case 3: {
            if (sessions.rowIds.length !== 0)
                return
            check(sessions.rowIds.length === 0, "AND across both tokens can empty the view")
            sessions.setSearch("")
            root.step = 4
            return
        }
        case 4: {
            // Blank restores; the canned sessions.changed push relists
            // SILENTLY (refresh_seq bump, no loading flag).
            if (sessions.rowIds.length !== 3 || sessions.refreshSeq < 2)
                return
            check(sessions.rowIds.length === 3, "blank query restores the full view")
            check(sessions.searchQuery === "", "the query buffer resets",
                  sessions.searchQuery)
            check(!sessions.loading, "the relist stayed silent (no spinner)",
                  String(sessions.loading))
            root.step = 5
            return
        }
        case 5: {
            // The canned active-list snapshot carries the chips.
            const running = root.chipOf("fx-store-beta-2")
            const waiting = root.chipOf("fx-store-gamma-3")
            if (running === "" && waiting === "")
                return
            check(running === "Running", "WORKING chip copy", running)
            check(waiting === "Needs input", "WAITING chip copy", waiting)
            const slots = sessions.chipSlots.join(",")
            check(sessions.chipSlots[sessions.rowIds.indexOf("fx-store-gamma-3")] === "warning",
                  "chips color from semantic status slots", slots)
            root.step = 6
            return
        }
        case 6: {
            // The OPEN handoff: the page's exact expression with the row's
            // STORED id. The profile-less chat engine surfaces its typed
            // error — the handoff demonstrably reached the resume wire.
            // (The chat engine stays DEFAULT here — no fixture — so the
            // resume attempt is the only observable.)
            chat.openSession(sessions.rowIds[0])
            root.step = 7
            return
        }
        case 7: {
            if (chat.error.length === 0)
                return
            check(chat.error === "Connect to a dashboard first (Connect screen).",
                  "the resume handoff reached the chat bridge with the STORED id",
                  chat.error)
            check(sessions.rowIds[0] === "fx-store-alpha-1",
                  "the handed-off id came from the sessions row", sessions.rowIds[0])
            root.step = 8
            root.finish()
            return
        }
        default:
            return
        }
    }

    function finish() {
        var lines = report.join("\n")
        lines += "\n" + report.length + " sessions smoke checks, " + failures + " failed"
        sessions.finishSessionsmoke(failures > 0, lines)
    }

    // QML watchdog (the Rust-side one in main.rs covers a broken page load).
    Timer {
        interval: 20000
        running: true
        onTriggered: {
            root.failures++  // a timeout is a failed check, never a silent pass
            root.report.push("FAIL watchdog timeout — the sessions smoke never finished (step " + root.step + ")")
            root.finish()
        }
    }

    Connections {
        target: sessions
        function onSessionsmokeFinish() {
            Qt.quit()
        }
    }

    Connections {
        target: chat
        function onChatsmokeFinish() {
            Qt.quit()
        }
    }
}