// Card E2.2 cron smoke driver (`--cronsmoke`): the offscreen pipeline smoke
// against the IN-MEMORY canned fixture (no sockets, no stores). The REAL
// CronScreen page is instantiated (after the fixture arms) so the page's
// state views, badges and dialogs genuinely run — the driver only pumps and
// advances a step machine. Mirrors the LogsSmoke discipline: every check
// appends to the report; the verdict rides cron.finishCronsmoke →
// cronsmokeFinish → Qt.quit(), and main.rs consumes the CRONSMOKE_* statics.
// This root is loaded INSTEAD of main.qml.
//
// What the canned flow asserts (card step 5 fixtures):
// 1. the fixture list renders every display chain (state badge, alias
//    chains, humanized schedule, fire-error cue, action gates);
// 2. quick actions ride the engine ops: pause/resume re-list with flipped
//    badges, trigger re-lists without a local change;
// 3. delete is CONFIRM-GATED: request arms the dialog target, a cancel
//    keeps the row, a confirm removes it (and disarms);
// 4. a FAILED action keeps the rows and surfaces on actionError;
// 5. the `cron.changed` stand-in re-lists SILENTLY (no loading flag).
import QtQuick
import QtQuick.Controls

import com.m57.rustyhermes 1.0

ApplicationWindow {
    id: root
    width: 960
    height: 640
    visible: false
    color: Theme.colorBackground

    // The shell bridge the page binds (gotoScreen); inert here — the smoke
    // never navigates.
    Shell {
        id: shell
    }

    Cron {
        id: cron
    }

    // Row index by stored id (the parallel arrays' companion).
    function rowIndex(id) {
        for (var i = 0; i < cron.rowIds.length; ++i)
            if (cron.rowIds[i] === id)
                return i
        return -1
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
        report.push("cronsmoke: canned jobs + confirm-gated delete + silent push, in-memory")
        cron.startCronsmoke()
        // The fixture is armed BEFORE the page instantiates: the page's
        // activate/refresh then run against the fixture.
        pageLoader.active = true
        step = -1  // wait for the FIRST fixture snapshot + the start push
    }

    Loader {
        id: pageLoader
        anchors.fill: parent
        active: false
        sourceComponent: CronScreen {
            anchors.fill: parent
        }
    }

    property int step: -1
    property int lastSeq: 0
    property int pushSeq: 0

    Timer {
        id: driver
        interval: 30
        running: true
        repeat: true
        onTriggered: {
            cron.pumpCron()
            root.advance()
        }
    }

    function advance() {
        switch (root.step) {
        case -1: {
            if (cron.rowIds.length !== 7 || cron.refreshSeq < 2)
                return
            check(cron.error.length === 0 && !cron.loading,
                  "the fixture list renders silently (no error, no spinner)",
                  cron.error)
            check(cron.rowNames[0] === "Nowcast" && cron.rowBadges[0] === "Scheduled"
                  && cron.rowSlots[0] === "success",
                  "the active row renders its display state",
                  cron.rowNames[0] + "/" + cron.rowBadges[0])
            check(cron.rowScheduleRaw[0] === "every 5min"
                  && cron.rowRuns[0] === "exited" && cron.rowNexts[0] !== "",
                  "alias chains resolve (object display → raw)",
                  cron.rowScheduleRaw[0])
            check(cron.rowScheduleRaw[1] === "Every day at noon"
                  && cron.rowNexts[1] !== "",
                  "the legacy schedule_display + next_run_at spellings resolve",
                  cron.rowScheduleRaw[1] + "/" + cron.rowNexts[1])
            check(cron.rowScheduleHuman[2] === "Every Monday at 09:00",
                  "the primitive cron string humanizes",
                  cron.rowScheduleHuman[2])
            check(cron.rowBadges[3] === "Paused"
                  && cron.rowCanResume[3] === "true"
                  && cron.rowCanPause[3] === "false"
                  && cron.rowFires[3].indexOf("Fire failed") === 0,
                  "the paused row gates actions and carries the fire cue",
                  cron.rowFires[3])
            check(cron.rowRuns[4] === "Blocked (config)"
                  && cron.rowRuns[5] === "No change"
                  && cron.rowBadges[5] === "Completed",
                  "the sentinel run statuses render with their special copy",
                  cron.rowRuns[4] + "/" + cron.rowRuns[5])
            check(cron.rowCanPause[5] === "false"
                  && cron.rowCanResume[5] === "false",
                  "a completed row gets neither pause nor resume")
            root.step = 0
            return
        }
        case 0: {
            // Fixture leg 2 — pause: the RE-LIST shows the flipped badge.
            root.lastSeq = cron.refreshSeq
            cron.pause(cron.rowIds[root.rowIndex("fx-cron")])
            root.step = 1
            return
        }
        case 1: {
            const idx = root.rowIndex("fx-cron")
            if (cron.refreshSeq <= root.lastSeq || idx === -1 || cron.rowBadges[idx] !== "Paused")
                return
            check(cron.actionError.length === 0,
                  "pause completed: the re-list shows the Paused row",
                  cron.actionError)
            cron.resume("fx-cron")
            root.step = 2
            return
        }
        case 2: {
            const idx = root.rowIndex("fx-cron")
            if (cron.refreshSeq <= root.lastSeq || idx === -1 || cron.rowBadges[idx] !== "Scheduled")
                return
            check(cron.actionError.length === 0,
                  "resume completed: the row is back to Scheduled")
            root.lastSeq = cron.refreshSeq
            cron.trigger("fx-nowcast")
            root.step = 3
            return
        }
        case 3: {
            if (cron.refreshSeq <= root.lastSeq || cron.rowIds.length !== 7)
                return
            check(cron.actionError.length === 0,
                  "trigger completed: the list re-delivered, rows intact")
            cron.requestDelete("fx-cron")
            root.step = 4
            return
        }
        case 4: {
            if (cron.deleteTargetId !== "fx-cron")
                return
            check(cron.deleteTargetName === "Weekly report",
                  "the request arms the confirm dialog with the row name",
                  cron.deleteTargetName)
            check(root.rowIndex("fx-cron") !== -1,
                  "arming alone never deletes")
            cron.cancelDelete()
            root.step = 5
            return
        }
        case 5: {
            if (cron.deleteTargetId.length > 0)
                return
            check(root.rowIndex("fx-cron") !== -1,
                  "cancel disarms and keeps the row")
            // Again — confirm THIS time (mobile confirmDeleteJob).
            cron.requestDelete("fx-cron")
            root.step = 6
            return
        }
        case 6: {
            if (cron.deleteTargetId !== "fx-cron")
                return
            cron.confirmDelete()
            root.step = 7
            return
        }
        case 7: {
            if (cron.deleteTargetId.length > 0 || root.rowIndex("fx-cron") !== -1)
                return
            check(cron.rowIds.length === 6,
                  "the CONFIRMED delete removed the row (one tap alone cannot)",
                  cron.rowIds.join(","))
            root.lastSeq = cron.refreshSeq
            cron.pause("fx-fail")
            root.step = 8
            return
        }
        case 8: {
            if (cron.actionError.length === 0)
                return
            check(cron.actionError === "Failed to pause cron job: canned failure",
                  "a failed action surfaces the mobile copy",
                  cron.actionError)
            check(cron.rowIds.length === 6,
                  "the failed action KEPT the list", cron.rowIds.length)
            root.pushSeq = cron.refreshSeq
            cron.debugPushChanged()
            root.step = 9
            return
        }
        case 9: {
            // The silent-leg asserts only when the push actually landed.
            if (cron.refreshSeq <= root.pushSeq)
                return
            check(!cron.loading,
                  "the cron.changed stand-in re-listed SILENTLY (issue #784)")
            check(cron.rowIds.length === 6 && cron.error.length === 0
                  && cron.deleteTargetId.length === 0,
                  "the silent re-list kept the view state",
                  cron.rowIds.join(","))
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
        lines += "\n" + report.length + " cron smoke checks, " + failures + " failed"
        cron.finishCronsmoke(failures > 0, lines)
    }

    // QML watchdog (the Rust-side one in main.rs covers a broken page load).
    Timer {
        interval: 20000
        running: true
        onTriggered: {
            root.report.push("FAIL watchdog timeout — the cron smoke never finished (step " + root.step + ")")
            root.finish()
        }
    }

    Connections {
        target: cron
        function onCronsmokeFinish() {
            Qt.quit()
        }
    }
}