// Card T6 offscreen selftest driver — instantiated ONLY when shell.selftest
// (main.qml Loader). It replays RAW key events through the REAL dispatch
// (shell.handleKey with synthetic Qt key codes), asserts bridge-visible
// state one step per Timer tick (letting the event loop settle), then hands
// the log to shell.finishSelftest (main.rs consumes the verdict / exit code).
//
// What offscreen CANNOT simulate — asserted here only at bridge level, never
// faked: real OS/wire key delivery and its bubbling through a TextField,
// IME and layout variations, focus-ring rendering, StackView transition
// animation completing, and the process teardown of an actual quit() — quit
// is verified by matching only (shell.debugMatchAction). See the task
// comment and docs/protocol-notes.md.
import QtQuick

import click.mmb2.hermarchy 1.0

Item {
    id: driver

    // Synthetic Qt key codes + modifier bits — mirrors of the registry's
    // mirrored constants (shortcuts.rs `qt` module; shell unit tests pin
    // both sides of the same codes).
    readonly property int keyEscape: 0x01000000
    readonly property int keyBackspace: 0x01000003
    readonly property int keyReturn: 0x01000004
    readonly property int keyEnter: 0x01000005
    readonly property int keyUp: 0x01000013
    readonly property int keyDown: 0x01000015
    readonly property int keyQuestion: 0x3f
    readonly property int keySlash: 0x2f
    readonly property int keyL: 0x4c
    readonly property int keyF: 0x46
    readonly property int keyQ: 0x51
    readonly property int keyF5: 0x01000034
    readonly property int modShift: 0x02000000
    readonly property int modCtrl: 0x04000000

    property var log: []
    property bool failed: false
    property int checks: 0
    property int step: 0
    property int baselineSeq: 0

    readonly property var steps: [
        // ── baseline: screens surfaced, chat landing ──
        function() {
            driver.baselineSeq = shell.composerFocusSeq
            driver.expect(shell.currentScreen === "chat",
                          "landing screen is chat", shell.currentScreen)
            driver.expect(shell.screenIds.length === 8
                          && shell.screenLabels.join(",") === "Chat,Sessions,Connect,Logs,Cron,Kanban,Settings,Analytics",
                          "screens table surfaced from the registry (E3.4: 7th = Settings; E4.3: 8th = Analytics)")
        },
        // ── ? opens the palette with registry order + first row selected ──
        function() {
            var opened = shell.handleKey(driver.keyQuestion, 0, "?")
            driver.expect(opened === true,
                          "? opens the palette (key consumed)")
            driver.expect(shell.paletteOpen === true, "palette is open")
            driver.expect(shell.paletteIndex === 0,
                          "selection starts at the first row",
                          shell.paletteIndex)
            driver.expect(
                shell.paletteIds.join(",") === "nav.chat,nav.sessions,nav.connect,nav.logs,nav.cron,nav.kanban,nav.settings,nav.analytics,shell.screen_next,shell.screen_prev,app.zoom_in,app.zoom_out,app.zoom_reset,app.toggle_rail,app.toggle_desktop_notifications,app.settings,chat.focus_composer,app.open_palette,app.quit,chat.page_up,chat.page_down,chat.scroll_top,chat.scroll_bottom,chat.copy_last_agent,chat.toggle_blocks,app.new_chat,chat.open_switcher,chat.model_picker,chat.reasoning_picker,chat.slash_next,chat.slash_prev,chat.slash_accept,chat.slash_close,chat.transcript_up,chat.transcript_down,chat.transcript_first,chat.transcript_last,chat.transcript_toggle,chat.transcript_leave,chat.transcript_copy,chat.send,chat.recall_prev,chat.recall_next,chat.escape,chat.interrupt,chat.queue,chat.toggle_processes,chat.switch_prev,chat.switch_next,app.refresh",
                "registry order before filtering (Q7: 8 shell rows added)")
        },
        // ── typing edits the Rust-owned buffer and filters ──
        function() {
            driver.typeText("conn")
            driver.expect(shell.paletteQuery === "conn",
                          "typing writes the query buffer", shell.paletteQuery)
            // Q23: "conn" also matches chat.reasoning_picker (a subsequence hit,
            // like any fuzzy match); nav.connect still ranks first.
            driver.expect(shell.paletteIds.length === 2
                          && shell.paletteIds[0] === "nav.connect",
                          "fuzzy filter narrows to nav.connect first")
        },
        function() {
            // Two rows now: Down moves to the second, Up returns to nav.connect.
            shell.handleKey(driver.keyDown, 0, "")
            driver.expect(shell.paletteIndex === 1,
                          "Down moves to the second row",
                          shell.paletteIndex)
            shell.handleKey(driver.keyUp, 0, "")
            driver.expect(shell.paletteIndex === 0,
                          "Up returns to the first row",
                          shell.paletteIndex)
        },
        // ── Enter executes the selected command ──
        function() {
            var ran = shell.handleKey(driver.keyReturn, 0, "\r")
            driver.expect(ran === true && shell.paletteOpen === false,
                          "Enter is consumed and closes the palette")
            driver.expect(shell.currentScreen === "connect",
                          "commit executed nav.connect",
                          shell.currentScreen)
            driver.expect(shell.paletteQuery === "",
                          "query buffer reset on commit")
        },
        // ── the palette listing is screen-scoped ──
        function() {
            shell.handleKey(driver.keyQuestion, 0, "?")
            driver.expect(shell.paletteIds.length === 20,
                          "connect screen lists 20 commands (E4.3: 8 nav rows; Q6: Ctrl+N; Q7: 8 shell rows; Q8: desktop toggle)",
                          shell.paletteIds.length)
            driver.expect(shell.paletteIds.indexOf("chat.focus_composer") === -1,
                          "chat-scoped composer action is absent on connect")
            driver.expect(shell.paletteIds.indexOf("sessions.focus_search") === -1,
                          "sessions-scoped focus action is absent on connect")
            driver.expect(shell.paletteIds.indexOf("nav.logs") !== -1,
                          "nav.logs stays listed (Main scope, E1.4 seating)")
            driver.expect(shell.paletteIds.indexOf("nav.cron") !== -1,
                          "nav.cron stays listed (Main scope, E2.2 seating)")
            driver.expect(shell.paletteIds.indexOf("app.quit") !== -1,
                          "quit stays listed (Always scope)")
        },
        function() {
            driver.typeText("cha")
            shell.handleKey(driver.keyEnter, 0, "\r")
            driver.expect(shell.currentScreen === "chat",
                          "commit executed nav.chat", shell.currentScreen)
            driver.expect(shell.paletteOpen === false,
                          "palette closed after commit")
        },
        // ── modal printing: ? edits the buffer instead of re-opening ──
        function() {
            shell.handleKey(driver.keyQuestion, 0, "?")
            shell.handleKey(driver.keyQuestion, 0, "?")
            driver.expect(shell.paletteOpen === true,
                          "palette stays open while typing ?")
            driver.expect(shell.paletteQuery === "?",
                          "? goes to the query buffer inside the palette")
            shell.handleKey(driver.keyBackspace, 0, "")
            driver.expect(shell.paletteQuery === "",
                          "Backspace pops the query buffer")
            shell.handleKey(driver.keyEscape, 0, "")
            driver.expect(shell.paletteOpen === false && shell.paletteQuery === "",
                          "Esc closes and resets the buffer")
        },
        // ── selection clamps at both ends; no rows keeps the palette sane ──
        function() {
            shell.handleKey(driver.keyQuestion, 0, "?")
            for (var i = 0; i < 50; i++)
                shell.handleKey(driver.keyDown, 0, "")
            driver.expect(shell.paletteIndex === 49,
                          "Down clamps at the last of 50 chat rows (Q7 table + Q8 toggle + Q11 slash popup + queue + t_01bee4c7 transcript keys + Q22 copy + Q23 pickers)",
                          shell.paletteIndex)
            for (var j = 0; j < 50; j++)
                shell.handleKey(driver.keyUp, 0, "")
            driver.expect(shell.paletteIndex === 0,
                          "Up clamps back at the first row",
                          shell.paletteIndex)
            driver.typeText("zzz")
            driver.expect(shell.paletteIds.length === 0,
                          "a missed filter empties the row list")
            driver.expect(shell.paletteIndex === 0,
                          "selection is sane on an empty list")
            driver.expect(
                shell.handleKey(driver.keyReturn, 0, "\r") === true,
                "empty-list Enter is still consumed")
            driver.expect(shell.paletteOpen === true,
                          "no-row Enter does not close the palette")
            shell.handleKey(driver.keyEscape, 0, "")
        },
        // ── lenient text combos survive layout variants ──
        function() {
            var opened = shell.handleKey(driver.keySlash, driver.modShift, "?")
            driver.expect(opened === true && shell.paletteOpen === true,
                          "Shift+/ text-combo opens the palette too")
            shell.handleKey(driver.keyEscape, 0, "")
        },
        // ── focus composer: consumed, seq bumps observable ──
        function() {
            var ran = shell.handleKey(driver.keyL, driver.modCtrl, "")
            driver.expect(ran === true,
                          "Ctrl+L consumed on the chat screen")
            driver.expect(
                shell.composerFocusSeq === driver.baselineSeq + 1,
                "focus composer bumped the observable seq",
                shell.composerFocusSeq)
        },
        function() {
            // Q7 bound F5 (app.refresh); F7 stays unbound for this probe.
            var ran = shell.handleKey(0x01000036 /* Qt.Key_F7 */, 0, "")
            driver.expect(ran === false, "unbound keys fall through")
        },
        // ── quit is verified by MATCHING only (never executed) ──
        function() {
            driver.expect(
                shell.debugMatchAction(driver.keyQ, driver.modCtrl, "q") === "app.quit",
                "Ctrl+Q matches app.quit (match-only)")
            driver.expect(
                shell.debugMatchAction(driver.keyQuestion, driver.modShift, "?") === "app.open_palette",
                "? matches app.open_palette (match-only)")
            driver.expect(
                shell.debugMatchAction(0x01000036 /* Qt.Key_F7 */, 0, "") === "",
                "unbound keys match nothing (F7; F5 is app.refresh since Q7)")
        },
        // ── Q10: the inline prompt keys are live only while a prompt waits
        // on the chat screen (match-only; the shell reports the flag) ──
        function() {
            shell.navTo(0)
            driver.expect(
                shell.debugMatchAction(Qt.Key_Y, Qt.AltModifier, "y") === "",
                "Alt+Y matches nothing without a pending prompt")
            shell.setPromptPending(true)
            driver.expect(
                shell.debugMatchAction(Qt.Key_Y, Qt.AltModifier, "y") === "chat.prompt_allow_once",
                "Alt+Y matches allow-once while a prompt waits (match-only)")
            driver.expect(
                shell.debugMatchAction(Qt.Key_Tab, 0, "") === "chat.prompt_focus",
                "Tab matches prompt focus while a prompt waits (match-only)")
            shell.setPromptPending(false)
        },
        // ── T10: the seeded Omarchy fixture applied ALREADY AT LOAD ──
        function() {
            driver.expect(Theme.themeSource === "omarchy:catppuccin",
                          "seeded omarchy state applied at load", Theme.themeSource)
            driver.expect(Theme.isDark === true, "mode key resolved dark",
                          String(Theme.isDark))
            driver.expect(driver.hexOf(Theme.colorBackground) === "#1e1e2e",
                          "background from colors.toml",
                          driver.hexOf(Theme.colorBackground))
            driver.expect(driver.hexOf(Theme.colorSurface) === "#313244",
                          "surface maps lighter_background",
                          driver.hexOf(Theme.colorSurface))
            driver.expect(driver.hexOf(Theme.colorAccent) === "#89b4fa",
                          "accent from colors.toml", driver.hexOf(Theme.colorAccent))
        },
        // ── watcher + palette-swap: rewritten state file, real poll loop ──
        function() {
            Theme.debugLightFixture()
            Theme.poll()
            driver.expect(Theme.themeSource === "omarchy:latte",
                          "poll picked up the rewritten state file", Theme.themeSource)
            driver.expect(Theme.isDark === false, "light mode from the latte fixture",
                          String(Theme.isDark))
            driver.expect(driver.hexOf(Theme.colorBackground) === "#eff1f5",
                          "palette-swap updated the dynamic property",
                          driver.hexOf(Theme.colorBackground))
            driver.expect(driver.hexOf(Theme.colorTextDim) === "#9ca0b0",
                          "dim maps the dark_foreground/color8 chain (Q1)",
                          driver.hexOf(Theme.colorTextDim))
        },
        // ── fallback: forced DEFAULT preset (neutral slate, semantic status) ──
        function() {
            Theme.debugApplyDefault()
            driver.expect(Theme.themeSource === "default",
                          "graceful fallback applies the DEFAULT preset",
                          Theme.themeSource)
            driver.expect(driver.hexOf(Theme.colorBackground) === "#0f1416",
                          "fallback background is the neutral slate dark",
                          driver.hexOf(Theme.colorBackground))
            driver.expect(driver.hexOf(Theme.colorSuccess) === "#81d692",
                          "status stays semantic (DEFAULT set) under omarchy too",
                          driver.hexOf(Theme.colorSuccess))
        },
        // ── re-resolve: back to the current state (dynamic properties again) ──
        function() {
            Theme.debugApplyCurrent()
            driver.expect(Theme.themeSource === "omarchy:latte",
                          "re-resolve re-applies the current host theme",
                          Theme.themeSource)
            driver.expect(driver.hexOf(Theme.colorBackground) === "#eff1f5",
                          "palette-swap goes both directions",
                          driver.hexOf(Theme.colorBackground))
        },
        // ── rail-invokable probe: NavRail clicks are the mouse-owned path
        // the key replay never touches; this pins the QML-visible invokable
        // name against a silent naming mismatch (see protocol-notes) ──
        function() {
            shell.navTo(2)
            driver.expect(shell.currentScreen === "connect",
                          "rail invokable navTo executes nav.connect (mouse path)",
                          shell.currentScreen)
            shell.navTo(1)
            driver.expect(shell.currentScreen === "sessions",
                          "rail invokable navTo goes to the sessions screen",
                          shell.currentScreen)
            // E1.4: the appended 4th rail seat (the logs page instantiates —
            // its bridge ops are no-ops against the hermetic selftest engine).
            shell.navTo(3)
            driver.expect(shell.currentScreen === "logs",
                          "rail invokable navTo reaches the logs screen (E1.4)",
                          shell.currentScreen)
            // E2.2: the appended 5th rail seat (the cron page instantiates
            // under the same hermetic no-op discipline).
            shell.navTo(4)
            driver.expect(shell.currentScreen === "cron",
                          "rail invokable navTo reaches the cron screen (E2.2)",
                          shell.currentScreen)
            // E2.4: the appended 6th rail seat (the kanban page instantiates
            // with its hermetic no-op: no sockets in selftest mode).
            shell.navTo(5)
            driver.expect(shell.currentScreen === "kanban",
                          "rail invokable navTo reaches the kanban screen (E2.4)",
                          shell.currentScreen)
            // E3.4: the appended 7th and final rail seat (the settings
            // shell page instantiates; its config section's engine ops
            // are no-ops against the hermetic selftest — no sockets).
            shell.navTo(6)
            driver.expect(shell.currentScreen === "settings",
                          "rail invokable navTo reaches the settings screen (E3.4)",
                          shell.currentScreen)
            shell.navTo(0)
            driver.expect(shell.currentScreen === "chat",
                          "rail invokable navTo goes back to chat",
                          shell.currentScreen)
        },
        // ── E1.2: the sessions screen replay — screen-scoped focus search
        // (Ctrl+F bumps the observable seq, chat focus_composer pattern) ──
        function() {
            var focusSearchBase = shell.searchFocusSeq
            shell.navTo(1)
            driver.expect(shell.currentScreen === "sessions", "on sessions (E1.2 replay)")
            var ran = shell.handleKey(driver.keyF, driver.modCtrl, "")
            driver.expect(ran === true, "Ctrl+F consumed on the sessions screen")
            driver.expect(
                shell.searchFocusSeq === focusSearchBase + 1,
                "focus search bumped the observable seq", shell.searchFocusSeq)
            shell.handleKey(driver.keyEscape, 0, "") // close the palette if open
            shell.navTo(0)
            // Off-chat: unbound — sessions.focus_search must not fire on chat
            driver.expect(
                shell.handleKey(driver.keyF, driver.modCtrl, "") === false,
                "Ctrl+F falls through off the sessions screen")
        }
    ]

    Timer {
        interval: 40
        running: true
        repeat: true
        onTriggered: driver.runStep()
    }

    function expect(cond, name, detail) {
        driver.checks++
        if (cond) {
            driver.log.push("ok   " + name)
        } else {
            driver.failed = true
            driver.log.push("FAIL " + name
                            + (detail !== undefined ? " — " + detail : ""))
        }
    }

    // Type a query string one printable keystroke at a time.
    function typeText(text) {
        for (var i = 0; i < text.length; i++) {
            var ch = text[i]
            shell.handleKey(ch.charCodeAt(0), 0, ch)
        }
    }

    // Render a QML color value type as #rrggbb (r/g/b/a are 0..1 floats).
    // Plain JS math on the accessors — Qt.rgba/Qt.color constructors are
    // banned outside theme code (the color-literal guard).
    function hexOf(c) {
        var n = function(v) {
            return ("0" + Math.round(v * 255).toString(16)).slice(-2)
        }
        return "#" + n(c.r) + n(c.g) + n(c.b)
    }

    function runStep() {
        if (driver.step >= driver.steps.length) {
            var verdict = (driver.failed ? "FAILED" : "all ok")
            shell.finishSelftest(driver.failed,
                driver.log.join("\n")
                + "\n" + driver.checks + " checks, " + verdict
                + " — offscreen replay through shell.handleKey/"
                + "debugMatchAction (registry dispatch)")
            return
        }
        var run = driver.steps[driver.step]
        driver.step++
        try {
            run()
        } catch (err) {
            driver.failed = true
            driver.log.push("FAIL step " + (driver.step - 1)
                            + " threw: " + err)
        }
        if (driver.failed) {
            // Stop collecting: the first group of failures defines the bug.
            shell.finishSelftest(true, driver.log.join("\n")
                + "\n stopped early after step " + (driver.step - 1)
                + " of " + driver.steps.length
                + " — offscreen replay through shell.handleKey")
        }
    }
}