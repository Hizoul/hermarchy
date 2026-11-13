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
// 9. E2.5 drill-in task detail (steps 18+): the canned blocked card t_k5
//    pushes the REAL KanbanTaskDetail page — the block question leads,
//    the comment POST rides the exact {body, author} wire, Answer&unblock
//    sends the exact {"status":"ready"} PATCH field-for-field with the
//    comment, the board re-snapshots and exactly one dispatcher nudge
//    arms, the gate sets render per status (blocked/ready/todo/running/
//    done) with Complete demanding the summary dialog and Block/Archive
//    the confirm, the empty/illegal local moves never reach the wire,
//    the worker-log tail loads, and pop returns to the intact board.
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
    property bool reopenedForEnter: false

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
    // Q3 keyboard probes (the column and board the cursor stood on).
    property int probeCol: -1
    property string probeBoard: ""
    property int lastSeq: 0
    property int baselineReloads: 0
    property int stableTicks: 0
    property int answerNudges: 0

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
            root.step = 18
            return
        }
        case 18: {
            // ── E2.5: the board card affordance pushes the drill-in detail
            // (the REAL KanbanTaskDetail page opens its own task) ──
            pageLoader.item.openTaskDetail("t_k5")
            root.step = 19
            return
        }
        case 19: {
            if (pageLoader.item.drillDepth !== 2
                    || kanban.detailTaskId !== "t_k5"
                    || kanban.detailTitle.length === 0)
                return
            check(kanban.detailTitle === "Blocked card"
                  && kanban.detailStatus === "blocked"
                  && kanban.detailAssignee === "ops"
                  && kanban.detailPriority === "3",
                  "the drill-in opens the typed detail (meta renders)",
                  kanban.detailTitle + "/" + kanban.detailStatus)
            check(kanban.detailQuestion ===
                  "Which schema should the store use - v1 or v2?",
                  "the block_reason LEADS (newest reasoned block wins)",
                  kanban.detailQuestion)
            check(kanban.detailBlockKind === "needs_input"
                  && kanban.detailRecurrences === "2",
                  "the block-kind chips render current while blocked",
                  kanban.detailBlockKind + "/" + kanban.detailRecurrences)
            check(kanban.detailActionLabels.join(",") ===
                  "Triage,Unblock,Complete,Archive",
                  "the blocked gate set hides every illegal action",
                  kanban.detailActionLabels.join(","))
            check(kanban.detailActionNeedsConfirm.join(",") ===
                  "false,false,true,true"
                  && kanban.detailActionNeedsSummary.join(",") ===
                  "false,false,true,false",
                  "the gate flags carry the dialog rules",
                  kanban.detailActionNeedsConfirm.join(",") + "/"
                  + kanban.detailActionNeedsSummary.join(","))
            check(kanban.detailEventLabels.indexOf("Blocked") >= 0
                  && kanban.detailEventLabels.join("|")
                         .indexOf("Unblocked") >= 0,
                  "the timeline renders blocked + the past unblocked",
                  kanban.detailEventLabels.join("|"))
            check(kanban.detailEventDetails.join("|")
                          .indexOf("Which schema should the store use") >= 0,
                  "the reasoned block carries the question detail",
                  kanban.detailEventDetails.join("|"))
            root.step = 20
        }
        case 20: {
            // ── the worker-log expander: deferred fetch through the op ──
            kanban.loadTaskLog()
            root.step = 21
            return
        }
        case 21: {
            if (kanban.detailLog.length === 0)
                return
            check(kanban.detailLog.indexOf("loop: tick") > 0
                  && kanban.detailLogHint.indexOf("truncated") > 0
                  && kanban.detailLogState.indexOf("truncated=true") > 0,
                  "the worker-log tail loads (truncated header noted)",
                  kanban.detailLogState)
            root.step = 22
        }
        case 22: {
            // ── comment submit: EXACT wire shape, no board trip ──
            root.lastSeq = kanban.refreshSeq
            root.baselineReloads = kanban.fixtureReloads
            kanban.submitComment("the answer rides a comment")
            root.step = 23
            return
        }
        case 23: {
            if (kanban.detailCommentWire.length === 0)
                return
            check(kanban.detailCommentWire ===
                  '{"author":"desktop","body":"the answer rides a comment"}',
                  "the comment POST rides the exact {body, author} wire",
                  kanban.detailCommentWire)
            root.stableTicks = 0
            root.step = 24
        }
        case 24: {
            if (kanban.refreshSeq !== root.lastSeq) {
                check(false, "a comment must NOT reload the board",
                      root.lastSeq + " -> " + kanban.refreshSeq)
                root.step = 25
                return
            }
            root.stableTicks++
            if (root.stableTicks < 5)
                return
            check(kanban.fixtureReloads === root.baselineReloads
                  && kanban.detailCommentAuthors.lastIndexOf("desktop")
                     === kanban.detailCommentAuthors.length - 1,
                  "the comment re-fetches the detail only (row rides in)",
                  kanban.detailCommentAuthors.join("|"))
            root.step = 25
        }
        case 25: {
            // ── page-level dialog gates: no wire either way ──
            const page = pageLoader.item.detailPage
            page.pressAction("Complete")
            check(page.summaryOpen,
                  "Complete demands the summary dialog (blank never PATCHes)")
            page.summaryOpen = false
            page.pressAction("Archive")
            check(page.confirmAction === "Archive",
                  "Archive demands the confirm dialog", page.confirmAction)
            // ── confirm keys (registry ConfirmDialog scope). The scope is
            // the kanban screen, so the shell moves there first (the smoke's
            // shell is otherwise parked on chat). Esc cancels: the popup
            // closes, nothing reaches the wire, the page stays. ──
            check(shell.navTo(5), "the shell is on the kanban screen for the confirm keys")
            check(shell.handleKey(Qt.Key_Escape, 0, "") === true
                  && page.confirmAction === ""
                  && pageLoader.item.drillDepth === 2
                  && kanban.detailActionWire.length === 0,
                  "Esc cancels the confirm (popup closes, no wire)",
                  page.confirmAction + "/" + kanban.detailActionWire)
            // Backspace cancels the same way and is consumed (never reaches
            // another handler).
            page.pressAction("Archive")
            check(shell.handleKey(Qt.Key_Backspace, 0, "") === true
                  && page.confirmAction === ""
                  && kanban.detailActionWire.length === 0,
                  "Backspace cancels the confirm and is consumed",
                  page.confirmAction + "/" + kanban.detailActionWire)
            // The ? palette lists the confirm keys while the confirm is open.
            page.pressAction("Archive")
            check(shell.handleKey(Qt.Key_Question, 0, "?") === true
                  && shell.paletteOpen
                  && shell.paletteIds.indexOf("kanban.confirm") >= 0
                  && shell.paletteIds.indexOf("kanban.confirm_cancel") >= 0,
                  "? lists the confirm keys while the confirm is open",
                  shell.paletteIds.join(","))
            check(shell.handleKey(Qt.Key_Escape, 0, "") === true
                  && !shell.paletteOpen && page.confirmAction === "Archive",
                  "Esc closes the palette first; the confirm stays open")
            check(shell.handleKey(Qt.Key_Escape, 0, "") === true
                  && page.confirmAction === "",
                  "Esc then cancels the confirm")
            page.confirmAction = ""
            // An illegal local move from a stale binding: engine-refused,
            // nothing on the wire, everything left as-is.
            kanban.applyAction("Ready", "")
            root.step = 26
            return
        }
        case 26: {
            if (kanban.detailError.indexOf("not offered") < 0)
                return
            check(kanban.detailActionWire.length === 0
                  && kanban.detailStatus === "blocked"
                  && kanban.detailActionLabels.join(",") ===
                  "Triage,Unblock,Complete,Archive",
                  "the local gate refused the illegal move BEFORE the wire",
                  kanban.detailError)
            root.step = 27
            return
        }
        case 27: {
            // ── the needs_input ANSWER: comment + UNBLOCK pair ──
            root.lastSeq = kanban.refreshSeq
            root.answerNudges = kanban.fixtureNudges
            kanban.applyAnswer("The store keeps the typed v1 client.")
            root.step = 28
            return
        }
        case 28: {
            if (kanban.detailStatus !== "ready")
                return
            check(kanban.detailCommentWire ===
                  '{"author":"desktop","body":"The store keeps the typed v1 client."}'
                  && kanban.detailActionWire === '{"status":"ready"}',
                  "Answer&unblock sends the comment then the EXACT unblock PATCH",
                  kanban.detailCommentWire + " -> " + kanban.detailActionWire)
            check(kanban.refreshSeq === root.lastSeq + 1,
                  "the action re-snapshots the board exactly once",
                  root.lastSeq + " -> " + kanban.refreshSeq)
            root.step = 29
            return
        }
        case 29: {
            if (kanban.fixtureNudges < root.answerNudges + 1)
                return
            check(kanban.fixtureNudges === root.answerNudges + 1,
                  "the freed task arms exactly one dispatcher nudge",
                  kanban.fixtureNudges)
            root.step = 30
            return
        }
        case 30: {
            // ── the board moved the card; the detail shows the next set ──
            const k5 = root.cardIndex("t_k5")
            if (k5 === -1)
                return
            check(kanban.cardStatuses[k5] === "READY",
                  "the board re-snapshot moved the unblocked card to ready",
                  kanban.cardStatuses[k5])
            check(kanban.detailActionLabels.join(",") ===
                  "Triage,Block,Complete,Archive"
                  && kanban.detailActionLabels.indexOf("Unblock") < 0,
                  "the ready gate set replaced the blocked one",
                  kanban.detailActionLabels.join(","))
            check(kanban.detailEventLabels.lastIndexOf("Unblocked (Ready)")
                  === kanban.detailEventLabels.length - 1,
                  "the unblock event renders the suffixed landing status",
                  kanban.detailEventLabels.join("|"))
            root.step = 31
            return
        }
        case 31: {
            // ── Complete WITH the summary (result = summary, same string) ──
            root.lastSeq = kanban.refreshSeq
            root.answerNudges = kanban.fixtureNudges
            kanban.applyAction("Complete", "the detail surface landed")
            root.step = 32
            return
        }
        case 32: {
            if (kanban.detailStatus !== "done")
                return
            check(kanban.detailActionWire ===
                  '{"status":"done","result":"the detail surface landed","summary":"the detail surface landed"}',
                  "the completion PATCH rides status+summary+result (same string)",
                  kanban.detailActionWire)
            check(kanban.refreshSeq === root.lastSeq + 1
                  && kanban.detailActionLabels.join(",") ===
                  "Triage,Ready,Archive",
                  "the done gate set renders after completion",
                  kanban.detailActionLabels.join(","))
            root.step = 33
            return
        }
        case 33: {
            if (kanban.fixtureNudges < root.answerNudges + 1)
                return
            check(kanban.fixtureNudges === root.answerNudges + 1,
                  "the completion arms its own single nudge",
                  kanban.fixtureNudges)
            root.step = 34
            return
        }
        case 34: {
            // ── Esc/Back pops to the intact board ──
            pageLoader.item.popDetail()
            root.step = 35
            return
        }
        case 35: {
            if (pageLoader.item.drillDepth !== 1)
                return
            check(kanban.detailOpen === false
                  && kanban.detailTaskId.length === 0,
                  "popping closes the detail state back to the board")
            const k5 = root.cardIndex("t_k5")
            check(k5 !== -1 && root.cardIndex("t_k1") !== -1
                  && kanban.cardIds.length === 6,
                  "the board survived the drill-in round trip",
                  kanban.cardIds.join(","))
            // ── the todo + running gate sets (engine fetch, no push) ──
            kanban.openTask("t_k1")
            root.step = 36
            return
        }
        case 36: {
            if (kanban.detailTaskId !== "t_k1" || kanban.detailBusy)
                return
            check(kanban.detailActionLabels.join(",") === "Triage,Ready,Archive",
                  "the todo gate set renders",
                  kanban.detailActionLabels.join(","))
            kanban.openTask("t_k4")
            root.step = 37
            return
        }
        case 37: {
            if (kanban.detailTaskId !== "t_k4" || kanban.detailBusy)
                return
            check(kanban.detailActionLabels.join(",") ===
                  "Triage,Ready,Block,Complete,Archive",
                  "the running gate set renders (dispatcher moves stay hidden)",
                  kanban.detailActionLabels.join(","))
            root.step = 38
            return
        }
        case 38: {
            // ── Q3 keyboard: the page commands drive the Rust cursor; the
            // registry's kanban.close (Esc) pops a pushed detail. Steps 36-37
            // opened the engine detail WITHOUT pushing the page, so close it
            // at the engine level here. ──
            if (kanban.detailBusy)
                return
            kanban.closeDetail()
            root.step = 39
            return
        }
        case 39: {
            if (pageLoader.item.drillDepth !== 1)
                return
            check(kanban.detailTaskId.length === 0,
                  "kanban.close pops the open detail back to the board")
            pageLoader.item.command("kanban.first")
            root.step = 40
            return
        }
        case 40: {
            // Home lands on the first card of the cursor's column.
            const col = kanban.selectedCol
            const flat = kanban.selectedFlat
            check(col >= 0 && (flat < 0 || flat === Number(kanban.colStarts[col])),
                  "Home selects the first card of the column",
                  flat + "@" + col)
            pageLoader.item.command("kanban.last")
            root.step = 41
            return
        }
        case 41: {
            const col = kanban.selectedCol
            const flat = kanban.selectedFlat
            const visible = Number(kanban.colVisible[col])
            const start = Number(kanban.colStarts[col])
            check(visible === 0 ? flat < 0 : flat === start + visible - 1,
                  "End selects the last card of the column",
                  flat + "@" + col)
            // A mouse pick on the first card is the keyboard cursor's card too.
            kanban.selectCard(0)
            root.step = 42
            return
        }
        case 42: {
            check(kanban.selectedFlat === 0 && kanban.selectedCol >= 0,
                  "a card pick moves the cursor onto that card",
                  kanban.selectedFlat + "@" + kanban.selectedCol)
            root.probeCol = kanban.selectedCol
            pageLoader.item.command("kanban.move_right")
            root.step = 43
            return
        }
        case 43: {
            const expect = Math.min(root.probeCol + 1, kanban.colNames.length - 1)
            check(kanban.selectedCol === expect,
                  "Right steps one column (collapsed and empty columns included)",
                  kanban.selectedCol + " expected " + expect)
            pageLoader.item.command("kanban.move_left")
            root.step = 44
            return
        }
        case 44: {
            check(kanban.selectedCol === root.probeCol,
                  "Left returns the cursor to its column")
            pageLoader.item.command("kanban.open")
            root.step = 45
            return
        }
        case 45: {
            if (pageLoader.item.drillDepth !== 2 || kanban.detailBusy)
                return
            check(kanban.detailTaskId === kanban.cardIds[0],
                  "Enter opens the selected card's detail",
                  kanban.detailTaskId)
            pageLoader.item.command("kanban.close")
            root.step = 46
            return
        }
        case 46: {
            if (pageLoader.item.drillDepth !== 1)
                return
            check(kanban.detailTaskId.length === 0,
                  "Esc closes the detail back to the board")
            pageLoader.item.command("kanban.toggle_column")
            root.step = 47
            return
        }
        case 47: {
            check(kanban.colCollapsed[root.probeCol] === "true",
                  "c collapses the cursor's column")
            pageLoader.item.command("kanban.toggle_column")
            root.step = 48
            return
        }
        case 48: {
            check(kanban.colCollapsed[root.probeCol] === "false",
                  "c expands it again")
            if (kanban.boardIds.length < 2) {
                check(true, "board tabs: fixture has one board (tab keys skipped)")
                root.finish()
                return
            }
            root.probeBoard = kanban.selectedBoardId
            pageLoader.item.command("kanban.tab_next")
            root.step = 49
            return
        }
        case 49: {
            if (kanban.selectedBoardId === root.probeBoard)
                return
            check(kanban.selectedBoardId !== root.probeBoard,
                  "] moves to the next board tab")
            pageLoader.item.command("kanban.tab_prev")
            root.step = 50
            return
        }
        case 50: {
            if (kanban.selectedBoardId !== root.probeBoard)
                return
            check(true, "[ moves back to the previous board tab")
            root.step = 51
            return
        }
        case 51: {
            // ── Enter confirms: the gated action runs through the same
            // applyAction seam as the button, and the popup closes. Last
            // step on purpose: it archives the open card. The earlier steps
            // popped the detail, so reopen the blocked card first. ──
            if (pageLoader.item.drillDepth !== 2) {
                if (!root.reopenedForEnter) {
                    root.reopenedForEnter = true
                    pageLoader.item.openTaskDetail("t_k5")
                }
                return
            }
            const page = pageLoader.item.detailPage
            if (page === null || kanban.detailBusy || kanban.detailTitle.length === 0)
                return
            page.pressAction("Archive")
            check(page.confirmAction === "Archive",
                  "Archive opens the confirm again for the Enter check")
            check(shell.handleKey(Qt.Key_Return, 0, "\r") === true
                  && page.confirmAction === "",
                  "Enter consumed and the popup closes",
                  page.confirmAction)
            root.step = 52
            return
        }
        case 52: {
            // The archive rides the wire (async: poll for it).
            if (kanban.detailActionWire.length === 0)
                return
            check(kanban.detailActionWire === '{\"status\":\"archived\"}',
                  "Enter confirms: the archive PATCH rides the wire",
                  kanban.detailActionWire)
            root.step = 53
            return
        }
        case 53: {
            // ── t_d9c20e3c: the canned blocked card t_k5 has no run, so no
            // worker session rides its detail (the button and W stay hidden) ──
            if (kanban.detailBusy || kanban.detailTitle.length === 0)
                return
            check(kanban.detailWorkerSession.length === 0,
                  "a card without a run exposes no worker session",
                  kanban.detailWorkerSession)
            check(shell.handleKey(Qt.Key_Escape, 0, "") === true
                  && pageLoader.item.drillDepth === 1,
                  "Esc pops the detail back to the board")
            root.step = 54
            return
        }
        case 54: {
            // ── the finished-op card t_o2 carries a run and its owner_admitted
            // session; W opens that worker session read-only ──
            if (pageLoader.item.drillDepth !== 1 || kanban.refreshSeq < 1)
                return
            pageLoader.item.openTaskDetail("t_o2")
            root.step = 55
            return
        }
        case 55: {
            if (kanban.detailTaskId !== "t_o2" || kanban.detailBusy
                    || kanban.detailWorkerSession.length === 0)
                return
            check(kanban.detailWorkerSession === "fx-worker-1",
                  "the run's owner_admitted event names the worker session",
                  kanban.detailWorkerSession)
            check(pageLoader.item.worker.watching === false,
                  "the worker view is closed until W is pressed")
            check(shell.handleKey(Qt.Key_W, 0, "w") === true,
                  "W is a registry key on the kanban screen")
            root.step = 56
            return
        }
        case 56: {
            // The fixture worker: canned history, then two event batches
            // (a tool call, its output, then streamed text).
            const worker = pageLoader.item.worker
            if (!worker.watching || worker.rowIds.length < 2)
                return
            if (worker.rowTerminals.join("").indexOf("analytics ok") < 0)
                return
            check(worker.sessionId === "fx-worker-1" && worker.status === "Live",
                  "the worker view watches the worker session live",
                  worker.sessionId + " " + worker.status)
            check(worker.rowKinds.indexOf("tool") >= 0,
                  "the tool call renders as a tool row while the worker runs")
            check(typeof worker.send === "undefined"
                  && typeof worker.interrupt === "undefined"
                  && typeof worker.submitPrompt === "undefined",
                  "the viewer exposes no session-control invokables")
            check(shell.handleKey(Qt.Key_Escape, 0, "") === true
                  && worker.watching === false
                  && pageLoader.item.drillDepth === 2,
                  "Esc closes the worker view first and keeps the detail")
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
            root.failures++
            root.report.push(
                "FAIL watchdog timeout — the kanban smoke never finished (step "
                + root.step + ") — depth=" + pageLoader.item.drillDepth
                + " dbusy=" + pageLoader.item.drillBusy
                + " id=" + kanban.detailTaskId + " busy=" + kanban.detailBusy
                + " status=" + kanban.detailStatus + " seq=" + kanban.refreshSeq)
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