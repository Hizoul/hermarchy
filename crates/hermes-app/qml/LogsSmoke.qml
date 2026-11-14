// Card E1.4 logs smoke driver (`--logssmoke`): the offscreen pipeline smoke
// against the IN-MEMORY canned fixture (no sockets, no stores). The REAL
// LogsScreen page is instantiated (after the fixture arms) so the page's
// own auto-refresh Timer, chips and state views genuinely run — the driver
// only pumps and advances a step machine. Mirrors the ChatSmoke/Sessions
// qml discipline: every check appends to the report; the verdict rides
// logs.finishLogssmoke → logssmokeFinish → Qt.quit(), and main.rs consumes
// the LOGSSMOKE_* statics. This root is loaded INSTEAD of main.qml.
//
// What the canned flow asserts (card step 4 fixtures):
// 1. the fixture snapshot renders the canned tail (default filters +
//    tolerant spellings) — the page Timer polls and the tail re-renders;
// 2. a filter change REFETCHES (fresh contents + the fetch counter);
// 3. auto-refresh toggling works both ways: the page armed the poll; a
//    poll-off + settle window stays still; re-arming ticks again.
import QtQuick
import QtQuick.Controls

import click.mmb2.hermarchy 1.0

ApplicationWindow {
    id: root
    width: 960
    height: 640
    visible: false
    color: Theme.colorBackground

    // The shell bridge the page binds (gotoScreen + Connections target);
    // inert here — the smoke never navigates.
    Shell {
        id: shell
    }

    Logs {
        id: logs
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

    Component.onCompleted: {
        report.push("logssmoke: canned responses + poll toggling, in-memory")
        logs.startLogssmoke()
        // The fixture is armed BEFORE the page instantiates: the page's
        // activate/refresh/startAutoRefresh then run against the fixture.
        pageLoader.active = true
        step = -1  // wait for the FIRST fixture snapshot through the pump
    }

    Loader {
        id: pageLoader
        anchors.fill: parent
        active: false
        sourceComponent: LogsScreen {
            anchors.fill: parent
        }
    }

    property int step: -1
    property int lastSeq: 0
    property int settleSeq: 0
    property int stopTicks: 0

    Timer {
        id: driver
        interval: 30
        running: true
        repeat: true
        onTriggered: {
            logs.pumpLogs()
            root.advance()
        }
    }

    function advance() {
        switch (root.step) {
        case -1: {
            // The first fixture snapshot arrived through the pump.
            if (logs.rowLines.length !== 5 || logs.refreshSeq < 1)
                return
            check(logs.filterFile === "agent" && logs.filterLevel === "ALL"
                  && logs.filterComponent === "all" && logs.filterLines === "100",
                  "filters mirror the mobile defaults",
                  logs.filterFile + "/" + logs.filterLevel + "/" + logs.filterComponent + "/" + logs.filterLines)
            check(logs.rowLines[0].indexOf("boot") !== -1
                  && logs.rowLines[4].indexOf("turn failed") !== -1,
                  "the tail renders in wire order (newest last)",
                  logs.rowLines.join(" | "))
            check(logs.pollIntervalMs === 300,
                  "fixture cadence override surfaced (production is 5000)",
                  logs.pollIntervalMs)
            root.step = 0
            return
        }
        case 0: {
            // Fixture leg 2 — a filter chip tap refetches immediately.
            root.lastSeq = logs.refreshSeq
            logs.setFilterLevel("ERROR")
            root.step = 1
            return
        }
        case 1: {
            if (logs.refreshSeq <= root.lastSeq || logs.rowLines.length !== 1)
                return
            check(logs.rowLines[0].indexOf("turn failed") !== -1,
                  "level chip tap refetched the tail (fresh contents)", logs.rowLines.join(","))
            check(logs.filterLevel === "ERROR",
                  "the filter mirror updated", logs.filterLevel)
            root.step = 2
            return
        }
        case 2: {
            // Reset the level, then switch files: the `logs` spelling file.
            root.lastSeq = logs.refreshSeq
            logs.setFilterLevel("ALL")
            root.step = 3
            return
        }
        case 3: {
            if (logs.refreshSeq <= root.lastSeq || logs.rowLines.length !== 5)
                return
            check(logs.filterLevel === "ALL",
                  "the level reset restores the full agent tail", logs.rowLines.length)
            root.lastSeq = logs.refreshSeq
            logs.setFilterFile("gateway")
            root.step = 4
            return
        }
        case 4: {
            if (logs.refreshSeq <= root.lastSeq || logs.rowLines.length !== 2)
                return
            check(logs.rowLines[0].indexOf("transport accepted") !== -1,
                  "gateway file answers via the `logs` spelling (wire order)",
                  logs.rowLines.join(","))
            root.lastSeq = logs.refreshSeq
            logs.setFilterFile("errors")
            root.step = 5
            return
        }
        case 5: {
            if (logs.refreshSeq <= root.lastSeq)
                return
            check(logs.rowLines.length === 0 && logs.error.length === 0,
                  "a file with neither spelling renders the empty view", logs.error)
            root.lastSeq = logs.refreshSeq
            logs.setFilterFile("agent")
            root.step = 6
            return
        }
        case 6: {
            // Restore done: the poll legs count from a stable full tail.
            if (logs.refreshSeq <= root.lastSeq || logs.rowLines.length !== 5)
                return
            // Fixture leg 3 — the page ARMED the poll (mobile
            // LifecycleStartEffect parity) and the page Timer has been
            // ticking it on its own since load.
            if (pageLoader.item === null)
                return
            logs.stopAutoRefresh()
            root.step = 7
            return
        }
        case 7: {
            // Drain window: a poll tick already QUEUED when the flag flipped
            // still lands as one fetch (the op is fire-and-forget) — wait it
            // out; no assertions here.
            root.stopTicks++
            if (root.stopTicks < 15)
                return
            root.settleSeq = logs.refreshSeq
            root.stopTicks = 0
            root.step = 8
            return
        }
        case 8: {
            // Disarmed: no further tick may land through the next poll
            // window (380ms > the 300ms fixture interval — a running poll
            // would bump here).
            root.stopTicks++
            if (root.stopTicks < 12)
                return
            check(logs.refreshSeq === root.settleSeq,
                  "a disarmed poll stays still", root.settleSeq + " → " + logs.refreshSeq)
            check(logs.autoRefresh === false,
                  "the flag disarmed", String(logs.autoRefresh))
            logs.startAutoRefresh()
            root.step = 9
            return
        }
        case 9: {
            // Re-armed: the page Timer ticks again — both directions work.
            if (logs.refreshSeq === root.settleSeq)
                return
            check(logs.refreshSeq > root.settleSeq,
                  "re-arming ticks the poll again",
                  root.settleSeq + " → " + logs.refreshSeq)
            root.step = 10
            root.finish()
            return
        }
        default:
            return
        }
    }

    function finish() {
        var lines = report.join("\n")
        lines += "\n" + report.length + " logs smoke checks, " + failures + " failed"
        logs.finishLogssmoke(failures > 0, lines)
    }

    // QML watchdog (the Rust-side one in main.rs covers a broken page load).
    Timer {
        interval: 20000
        running: true
        onTriggered: {
            root.failures++  // a timeout is a failed check, never a silent pass
            root.report.push("FAIL watchdog timeout — the logs smoke never finished (step " + root.step + ")")
            root.finish()
        }
    }

    Connections {
        target: logs
        function onLogssmokeFinish() {
            Qt.quit()
        }
    }
}