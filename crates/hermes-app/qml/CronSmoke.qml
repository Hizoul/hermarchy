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
// 5. the `cron.changed` stand-in re-lists SILENTLY (no loading flag);
// 6. the EDITOR (E2.3): the catalog/targets open, the validation gate
//    sends nothing, the create PUT/instantiate bodies assert the EXACT
//    mobile field sets (via the fixture's save-wire log), the monitor
//    mutual-exclusion invariants, and the discard-confirm arm.
import QtQuick
import QtQuick.Controls

import click.mmb2.hermarchy 1.0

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

    // Row index by display NAME (the canned create/instantiate ids are
    // counter-suffixed — the smoke locates them by name).
    function rowIndexNamed(name) {
        for (var i = 0; i < cron.rowNames.length; ++i)
            if (cron.rowNames[i] === name)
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
            return
        }
        // ── the editor legs (E2.3): open → validation gate → create →
        // blueprint instantiate → monitor invariants → edit PUT → discard
        // confirm. The fixture records the exact save bodies in
        // cron.debugSaveWire; the canned list mutates so the re-list
        // provably reflects each save. ──
        case 10: {
            if (cron.editorOpen)
                return
            cron.openEditorNew()
            root.step = 11
            return
        }
        case 11: {
            // The catalog fetch is part of the open op (serial engine).
            if (!cron.editorOpen || cron.editorBlueprintKeys.length === 0)
                return
            check(cron.editorIsNew && !cron.editorLoading && !cron.editorSaving,
                  "the new editor opens as-new with no load state")
            check(cron.editorBlueprintKeys.length === 1
                  && cron.editorBlueprintKeys[0] === "morning-brief"
                  && cron.editorBlueprintTitles[0] === "Morning briefing",
                  "the canned blueprint catalog serves the morning-brief row",
                  cron.editorBlueprintKeys.join(","))
            check(cron.editorDeliveryOptions.join(",") === "origin,local,telegram",
                  "the delivery options ride the mobile ordering rule",
                  cron.editorDeliveryOptions.join(","))
            check(cron.editorDeliveryNames.join(",") === "origin,Local (save only),Telegram",
                  "the delivery display names map targets (origin fixed)",
                  cron.editorDeliveryNames.join(","))
            check(cron.editorDeliver === "local" && !cron.editorDirty
                  && cron.editorScheduleError.length === 0 && cron.editorError.length === 0,
                  "the fresh editor defaults to the mobile state")
            // Blank + no blueprint → validation gate first (nothing sends).
            root.lastSeq = cron.refreshSeq
            cron.saveEditor()
            root.step = 12
            return
        }
        case 12: {
            if (cron.editorScheduleError !== "Schedule is required")
                return
            check(cron.debugSaveWire === "",
                  "the invalid form sent NOTHING (empty wire log)",
                  cron.debugSaveWire)
            check(!cron.editorSaving, "the validation gate never set saving")
            check(cron.refreshSeq === root.lastSeq,
                  "the validation gate never re-listed")
            // Fill the form (mobile updateEditorField).
            cron.setEditorField("schedule", "0 9 * * *")
            cron.setEditorField("name", "Test job")
            cron.setEditorField("prompt", "Say hi")
            root.step = 13
            return
        }
        case 13: {
            if (cron.editorScheduleError.length !== 0)
                return
            check(cron.editorSchedule === "0 9 * * *" && cron.editorName === "Test job"
                  && cron.editorPrompt === "Say hi"
                  && cron.editorScheduleError.length === 0,
                  "the filled form holds the values; a field change cleared the copy")
            cron.saveEditor()
            root.step = 14
            return
        }
        case 14: {
            if (cron.editorOpen || cron.debugSaveWire === "")
                return
            var create = JSON.parse(cron.debugSaveWire)
            check(create.name === "Test job" && create.schedule === "0 9 * * *"
                  && create.prompt === "Say hi"
                  && create.skills !== undefined && create.skills.length === 0
                  && create.deliver === undefined && create.no_agent === undefined,
                  "the create POST asserts the exact mobile field set (defaults omitted)",
                  cron.debugSaveWire)
            check(root.rowIndexNamed("Test job") !== -1
                  && cron.refreshSeq > root.lastSeq,
                  "the canned create re-listed with the new row")
            cron.openEditorNew()
            cron.selectBlueprint("morning-brief")
            root.step = 15
            return
        }
        case 15: {
            if (cron.editorSelectedBlueprintKey !== "morning-brief")
                return
            check(cron.editorSlotNames.join(",") === "time,deliver"
                  && cron.editorSlotValues.join(",") === "08:00,origin"
                  && cron.editorSlotTypes.join(",") === "time,enum"
                  && cron.editorSlotOptions[0] === ""
                  && cron.editorSlotOptions[1] === "origin\nlocal\ntelegram"
                  && cron.editorSlotHelps[0] === "24h local time, e.g. 08:00",
                  "selecting a blueprint seeds its slot defaults",
                  cron.editorSlotValues.join(","))
            check(cron.editorBlueprintDescription === "A short daily briefing.",
                  "the selected blueprint's description renders")
            cron.setBlueprintValue("time", "09:30")
            cron.saveEditor()
            root.step = 16
            return
        }
        case 16: {
            if (cron.editorOpen || cron.debugSaveWire.indexOf("blueprint") === -1)
                return
            var inst = JSON.parse(cron.debugSaveWire)
            check(inst.blueprint === "morning-brief"
                  && inst.values.time === "09:30" && inst.values.deliver === "origin",
                  "the blueprint save asserts the exact instantiate body",
                  cron.debugSaveWire)
            check(root.rowIndexNamed("Morning briefing") !== -1,
                  "the instantiate landed a CronJob row (the re-list shows it)")
            cron.openEditorNew()
            cron.setMonitorMode("script")
            cron.setEditorField("monitor_script", "check.sh")
            root.step = 17
            return
        }
        case 17: {
            if (cron.editorMonitorScript !== "check.sh" || cron.editorMonitorMode !== "script")
                return
            // Switching to url clears the script source (mode exclusivity).
            cron.setMonitorMode("url")
            root.step = 18
            return
        }
        case 18: {
            if (cron.editorMonitorMode !== "url" || cron.editorMonitorScript.length !== 0)
                return
            check(true, "switching the monitor mode cleared the other source")
            cron.setEditorField("monitor_url", "https://c/status")
            cron.toggleNoAgent()
            root.step = 19
            return
        }
        case 19: {
            if (!cron.editorNoAgent || cron.editorMonitorMode !== "off")
                return
            check(cron.editorMonitorUrl === "" && cron.editorMonitorScript === "",
                  "no-agent ON cleared the whole monitor section (backend invariant)")
            cron.closeEditor()
            root.step = 20
            return
        }
        case 20: {
            if (cron.editorOpen)
                return
            // The EDIT path: prefill from the canned row.
            cron.openEditor(cron.rowIds[root.rowIndexNamed("Nowcast")])
            root.step = 21
            return
        }
        case 21: {
            if (!cron.editorOpen || cron.editorLoading)
                return
            check(cron.editorJobId === "fx-nowcast" && !cron.editorIsNew
                  && cron.editorName === "Nowcast"
                  && cron.editorSchedule === "every 5min"
                  && cron.editorRunContinuity === true
                  && cron.editorMonitorMode === "script"
                  && cron.editorMonitorScript === "check.sh",
                  "the edit prefill ported the mobile chain (value/display, mode, continuity)",
                  cron.editorName + "/" + cron.editorSchedule)
            check(cron.editorDirty === true,
                  "a prefilled edit is ALWAYS dirty (mobile hasChanges quirk)")
            cron.setEditorField("name", "Nowcast v2")
            cron.setEditorField("monitor_script", "")
            cron.saveEditor()
            root.step = 22
            return
        }
        case 22: {
            if (cron.editorOpen || root.rowIndexNamed("Nowcast v2") === -1)
                return
            var put = JSON.parse(cron.debugSaveWire)
            if (put.updates === undefined)
                return
            check(put.updates.name === "Nowcast v2"
                  && put.updates.schedule === "every 5min"
                  && put.updates.deliver === "local"
                  && put.updates.skills.length === 0
                  && put.updates.model === null
                  && put.updates.no_agent === false
                  && put.updates.context_from !== null
                  && put.updates.context_from.length === 1
                  && put.updates.context_from[0] === "self"
                  && put.updates.monitor_script === null
                  && put.updates.monitor_url === null,
                  "the edit save asserts the exact updates map (nulls clear, continuity rides)",
                  cron.debugSaveWire)
            // The discard-confirm affordance (mobile quirk: ANY prefilled
            // edit asks): arm, assert, discard.
            cron.openEditor(cron.rowIds[root.rowIndexNamed("Nowcast v2")])
            root.step = 23
            return
        }
        case 23: {
            if (!cron.editorOpen || cron.editorLoading)
                return
            root.lastSeq = cron.refreshSeq
            pageLoader.item.editorCancel()
            if (!pageLoader.item.editorDiscardPending)
                return
            check(pageLoader.item.editorDiscardPending === true
                  && cron.editorOpen,
                  "closing a dirty edit arms the discard dialog (nothing closed yet)")
            pageLoader.item.editorDiscard()
            root.step = 24
            return
        }
        case 24: {
            if (cron.editorOpen)
                return
            check(cron.rowIds.length === 8,
                  "the discard kept the list", cron.rowIds.length)
            root.step = 25
            root.finish()
            return
        }
        default:
            return
        }
    }

    function finish() {
        // Stop both drivers first: a late tick must not re-enter finish().
        driver.running = false
        watchdog.running = false
        var lines = report.join("\n")
        lines += "\n" + report.length + " cron smoke checks, " + failures + " failed"
        cron.finishCronsmoke(failures > 0, lines)
    }

    // QML watchdog (the Rust-side one in main.rs covers a broken page load).
    // A timeout is a failed check: the gate must never read green when the
    // smoke did not run to its last step.
    Timer {
        id: watchdog
        interval: 20000
        running: true
        onTriggered: {
            root.check(false, "the cron smoke never reached its last step (watchdog timeout)",
                       "stalled at step " + root.step)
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