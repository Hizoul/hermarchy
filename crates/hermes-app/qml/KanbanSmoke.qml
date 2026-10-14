// Card E2.4 kanban smoke driver (--kanbansmoke): the offscreen pipeline
// smoke against the IN-MEMORY canned fixture (no sockets, no stores). The
// REAL KanbanScreen page is instantiated (after the fixture arms) so the
// page's states, columns and cards genuinely run — the driver only pumps
// and advances a step machine. CronSmoke discipline: every check appends
// to the report; the verdict rides kanban.finishKanbansmoke →
// kanbansmokeFinish → Qt.quit(), and main.rs consumes the KANBANSMOKE_*
// statics. This root is loaded INSTEAD of main.qml.
//
// What the canned flow asserts (card step 5 fixtures):
// 1. the boards + board A snapshot render every display chain (columns,
//    cards, status slots, counts, the auto-collapsed empty column);
// 2. the tail goes Live with the SUBSCRIBED cursor (wire shape asserted:
//    tailState carries board + since + status);
// 3. a backstop tick while Live reloads NOTHING (the !Live gate);
// 4. a burst of 3 event batches triggers EXACTLY ONE debounced re-fetch,
//    and the tail's since advanced with the batch cursor;
// 5. a board switch re-snapshots + re-tails with the NEW board's fresh
//    cursor (100 → 200 → 100), and switching back restores;
// 6. a canned close-1008 lands as BoardUnavailable with NO reconnect and
//    a pushed batch afterwards does NOT reload (the stopped tail); the
//    backstop tick then does reload (not Live → backstop refresh);
// 7. collapse toggles are engine state (no REST trip: refresh_seq moves
//    by 0 while the visible cards change);
// 8. nudge bursts coalesce into exactly one dispatcher nudge.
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

    Kanban {
        id: kanban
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
        report.push("kanbansmoke: canned boards + tail + burst + 1008, in-memory")
        kanban.startKanbansmoke()
        // The fixture is armed BEFORE the page instantiates: the page's
        // activate/refresh then run against the fixture.
        pageLoader.active = true
        root.step = 0  // 0 waits for the FIRST fixture snapshot
    }

    Loader {
        id: pageLoader
        anchors.fill: parent
        active: false
        sourceComponent: KanbanScreen {
            anchors.fill: parent
        }
    }

    property int step: -1
    property int lastSeq: 0
    property int baselineReloads: 0
    property int stableTicks: 0

    Timer {
        id: driver
        interval: 30
        running: true
        repeat: true
        onTriggered: {
            kanban.pumpKanban()
            root.advance()
        }
    }

    // The flat card list's row index by card id (fixture introspection).
    function cardIndex(id) {
        for (var i = 0; i < kanban.cardIds.length; ++i)
            if (kanban.cardIds[i] === id)
                return i
        return -1
    }

    function advance() {
        switch (root.step) {
        case 0: {
            // ── boards + board A snapshot render ──
            if (kanban.boardIds.length !== 2 || kanban.refreshSeq < 1)
                return
            check(kanban.boardIds.join(",") === "rusty-desktop,ops-board",
                  "the boards switcher renders the canned list",
                  kanban.boardIds.join(","))
            check(kanban.boardLabels.join(",") === "Desktop,Ops"
                  && kanban.boardSelected[0] === "true"
                  && kanban.boardSelected[1] === "false",
                  "the selected board renders display_name + flags",
                  kanban.boardLabels.join(","))
            check(kanban.selectedBoardId === "rusty-desktop",
                  "the board target chain landed on the current board",
                  kanban.selectedBoardId)
            check(kanban.colNames.join(",") === "todo,ready,running,review,blocked,done",
                  "the snapshot renders the wire column order",
                  kanban.colNames.join(","))
            check(kanban.colHeaders[0] === "Todo (2)",
                  "the column count renders in the header",
                  kanban.colHeaders[0])
            check(kanban.colSlots[0] === "neutral" && kanban.colSlots[1] === "info"
                  && kanban.colSlots[2] === "success" && kanban.colSlots[3] === "warning"
                  && kanban.colSlots[4] === "error" && kanban.colSlots[5] === "success",
                  "the column slots map the mobile status tones",
                  kanban.colSlots.join(","))
            const k1 = root.cardIndex("t_k1")
            check(kanban.cardIds.length === 6,
                  "the visible cards flatten after auto-collapse (review empty)",
                  kanban.cardIds.join(","))
            check(kanban.cardStatuses[k1] === "TODO" && kanban.cardStatusSlots[k1] === "neutral",
                  "the card status renders uppercase over its slot",
                  kanban.cardStatuses[k1])
            check(kanban.cardShortIds[k1] === "k1",
                  "the short id strips the t_ prefix", kanban.cardShortIds[k1])
            check(kanban.cardAssignees[k1] === "desktop-dev"
                  && kanban.cardPriorities[k1] === "2"
                  && kanban.cardComments[k1] === "3"
                  && kanban.cardLinks[k1] === "3"
                  && kanban.cardProgresses[k1] === "1/4",
                  "the card body renders assignee/priority/counts/progress",
                  [kanban.cardAssignees[k1], kanban.cardPriorities[k1],
                   kanban.cardComments[k1], kanban.cardLinks[k1],
                   kanban.cardProgresses[k1]].join("/"))
            check(kanban.cardSummaries[k1] === "columns render, events tail pending",
                  "latest_summary wins as the summary cell",
                  kanban.cardSummaries[k1])
            const k3 = root.cardIndex("t_k3")
            check(kanban.cardWarnings[k3] === "2"
                  && kanban.cardSummaries[k3].length === 0
                  && kanban.cardPriorities[k3] === "1",
                  "the warnings cue renders (error tone) and an absent summary hides",
                  kanban.cardWarnings[k3])
            const k5 = root.cardIndex("t_k5")
            check(kanban.cardSummaries[k5] === "body fallback when no summary"
                  && kanban.cardStatusSlots[k5] === "error",
                  "the summary falls back to body and blocked cards tone error",
                  kanban.cardSummaries[k5])
            const reviewAt = kanban.colNames.indexOf("review")
            check(kanban.colCollapsed[reviewAt] === "true"
                  && kanban.colVisible[reviewAt] === "0",
                  "the empty review column auto-collapsed (the board has work)",
                  kanban.colCollapsed.join(","))
            root.step = 1
            return
        }
        case 1: {
            // ── the canned tail: Live + the SUBSCRIBED cursor ──
            if (kanban.syncStatus !== "Live")
                return
            check(kanban.tailState.indexOf("b=rusty-desktop") === 0
                  && kanban.tailState.indexOf("since=100") > 0,
                  "the tail subscribed with the snapshot's fresh cursor",
                  kanban.tailState)
            root.step = 2
        }
        case 2: {
            // ── the backstop gate: while Live a tick reloads NOTHING ──
            root.lastSeq = kanban.refreshSeq
            kanban.debugPollTick()
            root.stableTicks = 0
            root.step = 3
        }
        case 3: {
            if (kanban.refreshSeq !== root.lastSeq) {
                check(false, "a backstop tick while Live must NOT reload",
                      "seq " + root.lastSeq + " -> " + kanban.refreshSeq)
                root.step = 4
                return
            }
            root.stableTicks++
            if (root.stableTicks < 5)
                return
            check(true, "a backstop tick while Live is gated (!Live polls only)")
            root.step = 4
        }
        case 4: {
            // ── the burst → EXACTLY ONE debounced re-fetch ──
            root.lastSeq = kanban.refreshSeq
            root.baselineReloads = kanban.fixtureReloads
            kanban.debugPushEvents()
            root.stableTicks = 0
            root.step = 5
        }
        case 5: {
            if (kanban.refreshSeq === root.lastSeq)
                return
            check(kanban.refreshSeq === root.lastSeq + 1,
                  "the 3-batch burst coalesced into EXACTLY ONE re-fetch",
                  root.lastSeq + " -> " + kanban.refreshSeq)
            check(kanban.tailState.indexOf("since=103") > 0,
                  "the tail cursor advanced with the batch cursor",
                  kanban.tailState)
            check(kanban.fixtureEvents === 3
                  && kanban.fixtureReloads - root.baselineReloads === 1,
                  "the fixture counted 3 batches against 1 reload",
                  kanban.fixtureEvents + "/" + (kanban.fixtureReloads - root.baselineReloads))
            root.step = 6
        }
        case 6: {
            // Board switch → fresh snapshot + fresh tail cursor.
            kanban.selectBoard("ops-board")
            root.step = 7
            return
        }
        case 7: {
            if (kanban.selectedBoardId !== "ops-board" || kanban.refreshSeq < 2)
                return
            check(kanban.colNames.join(",") === "todo,done",
                  "the ops board re-snapshots its own columns",
                  kanban.colNames.join(","))
            check(kanban.cardIds.join(",") === "t_o1,t_o2",
                  "the ops board renders only its own cards",
                  kanban.cardIds.join(","))
            check(kanban.boardSelected[0] === "false" && kanban.boardSelected[1] === "true",
                  "the switcher flags moved to the new board")
            check(kanban.tailState.indexOf("b=ops-board") === 0
                  && kanban.tailState.indexOf("since=200") > 0,
                  "the switch RE-TAILED with the new board's fresh cursor",
                  kanban.tailState)
            kanban.selectBoard("rusty-desktop")
            root.step = 8
            return
        }
        case 8: {
            if (kanban.selectedBoardId !== "rusty-desktop")
                return
            const k1 = root.cardIndex("t_k1")
            if (k1 === -1)
                return
            check(kanban.cardIds.length === 6 && kanban.tailState.indexOf("since=100") > 0,
                  "switching back re-tails with the restored board's cursor",
                  kanban.tailState)
            root.step = 9
            return
        }
        case 9: {
            // ── 1008 → BoardUnavailable + no reconnect + pushes ignored ──
            root.lastSeq = kanban.refreshSeq
            kanban.debugClose1008()
            root.step = 10
            return
        }
        case 10: {
            if (kanban.syncStatus !== "Board unavailable")
                return
            check(kanban.tailState.indexOf("attempts=1") > 0,
                  "the canned 1008 stopped the tail (1 attempt total)",
                  kanban.tailState)
            // A pushed batch afterwards must NOT reload the board.
            root.lastSeq = kanban.refreshSeq
            kanban.debugPushEvents()
            root.stableTicks = 0
            root.step = 11
            return
        }
        case 11: {
            if (kanban.refreshSeq !== root.lastSeq) {
                check(false, "a pushed batch after 1008 must NOT reload",
                      "seq moved " + root.lastSeq + " -> " + kanban.refreshSeq)
                root.step = 12
                return
            }
            root.stableTicks++
            if (root.stableTicks < 5)
                return
            check(kanban.syncStatus === "Board unavailable",
                  "the pushed batch after the stopped tail is ignored",
                  kanban.syncStatus)
            root.step = 12
        }
        case 12: {
            // ── the backstop reloads while NOT Live ──
            root.lastSeq = kanban.refreshSeq
            root.baselineReloads = kanban.fixtureReloads
            kanban.debugPollTick()
            root.step = 13
            return
        }
        case 13: {
            if (kanban.refreshSeq <= root.lastSeq)
                return
            check(kanban.fixtureReloads - root.baselineReloads === 1
                  && kanban.refreshSeq === root.lastSeq + 1,
                  "a backstop tick while not Live reloads exactly once",
                  (kanban.fixtureReloads - root.baselineReloads) + " -> " + kanban.refreshSeq)
            // ── collapse: engine state, NO REST trip ──
            root.lastSeq = kanban.refreshSeq
            kanban.toggleCollapse("todo")
            root.step = 14
            return
        }
        case 14: {
            if (root.cardIndex("t_k1") !== -1)
                return
            check(kanban.cardIds.length === 4
                  && kanban.refreshSeq === root.lastSeq,
                  "a collapse toggle hides only its own cards with NO refresh_seq bump",
                  kanban.cardIds.length + "/" + kanban.refreshSeq)
            kanban.toggleCollapse("todo")
            root.step = 15
            return
        }
        case 15: {
            if (root.cardIndex("t_k1") === -1)
                return
            check(kanban.cardIds.length === 6
                  && kanban.refreshSeq === root.lastSeq,
                  "toggling back restores the cards (engine state)", kanban.cardIds.length)
            // ── nudge burst coalesces ──
            kanban.debugNudge()
            kanban.debugNudge()
            kanban.debugNudge()
            root.step = 16
            return
        }
        case 16: {
            if (kanban.fixtureNudges < 1)
                return
            if (kanban.fixtureNudges > 1)
                return  // settle further before judging — debounced
            check(kanban.fixtureNudges === 1,
                  "a 3-nudge burst debounced into exactly one dispatcher nudge")
            // A second single nudge fires after its own window.
            kanban.debugNudge()
            root.step = 17
            return
        }
        case 17: {
            if (kanban.fixtureNudges !== 2)
                return
            check(kanban.fixtureNudges === 2,
                  "the next nudge fired after its window", kanban.fixtureNudges)
            root.finish()
            return
        }
        default:
            return
        }
    }

    function finish() {
        var lines = report.join("\n")
        lines += "\n" + report.length + " kanban smoke checks, " + failures + " failed"
        kanban.finishKanbansmoke(failures > 0, lines)
    }

    // QML watchdog (the Rust-side one in main.rs covers a broken page load).
    Timer {
        interval: 20000
        running: true
        onTriggered: {
            root.report.push("FAIL watchdog timeout — the kanban smoke never finished (step " + root.step + ")")
            root.finish()
        }
    }

    Connections {
        target: kanban
        function onKanbansmokeFinish() {
            Qt.quit()
        }
    }
}