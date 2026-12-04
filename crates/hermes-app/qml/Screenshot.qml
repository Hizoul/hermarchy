// Card Q0 `--screenshot` capture root (loaded INSTEAD of main.qml by
// `hermarchy --screenshot <screen> <out.png>`). It mirrors main.qml's bridge
// set and pump timer, navigates the REAL shell (NavRail + the page), arms the
// same in-memory fixtures the *Smoke.qml drivers use BEFORE the page
// instantiates (so no page talks to a gateway), waits until the fixture has
// rendered, grabs the window and quits with the verdict:
//   Qt.exit(0)  -> PNG written
//   Qt.exit(1)  -> render/grab failed or the readiness gate timed out
// Argv (read from Qt.application.arguments): --screenshot <id> <out.png>
// [--size WxH]. Rust validated the screen id and the theme before this loads.
import QtQuick
import QtQuick.Controls

import click.mmb2.hermarchy 1.0

// A plain Window (not ApplicationWindow): grabToImage completes only for the
// plain Window root in the offscreen dev container (verified with a probe).
Window {
    id: root
    visible: true
    width: 1280
    height: 800
    title: qsTr("Hermarchy (screenshot)")
    color: Theme.colorBackground
    // Card t_517f88be: the title-bar close quits the demo (no state is saved).
    onClosing: Qt.quit()

    // ── bridges: the same ids and pumps as main.qml (pages bind to them) ──
    App {
        id: app
    }

    Shell {
        id: shell
        // Q7: the saved (or --zoom) percent drives the Theme tokens from the
        // first frame, so the capture shows the requested zoom.
        Component.onCompleted: Theme.setZoomPercent(shell.zoomPercent)
    }

    Chat {
        id: chat
    }

    // Card t_517f88be: the demo window quits on Ctrl+Q (the registry's
    // app.quit emits quitRequested) and on the title-bar close button. The
    // capture never reaches these; main.qml does the same for the real app.
    Connections {
        target: shell
        function onQuitRequested() { Qt.quit() }
    }

    Sessions {
        id: sessions
    }

    Logs {
        id: logs
    }

    Cron {
        id: cron
    }

    Kanban {
        id: kanban
    }

    Analytics {
        id: analytics
    }

    Settings {
        id: settings
    }

    Config {
        id: config
    }

    Plugins {
        id: plugins
    }

    Mcp {
        id: mcp
    }

    ModelSettings {
        id: modelSettings
    }

    Providers {
        id: providers
    }

    Toolsets {
        id: toolsets
    }

    EnvKeys {
        id: envKeys
    }

    Skills {
        id: skills
    }

    Timer {
        interval: 33
        running: true
        repeat: true
        onTriggered: {
            app.pumpEvents()
            chat.pumpChats()
            sessions.pumpSessions()
            logs.pumpLogs()
            cron.pumpCron()
            kanban.pumpKanban()
            config.pumpConfig()
            plugins.pumpPlugins()
            mcp.pumpMcp()
            modelSettings.pumpModelSettings()
            providers.pumpProviders()
            toolsets.pumpToolsets()
            envKeys.pumpKeys()
            skills.pumpSkills()
            analytics.pumpAnalytics()
            // Demo: the chat fixture shows its canned turn as soon as the
            // chat page is live (the capture gate sends it the same way).
            if (root.demo && !root.chatSent && root.loadedScreen === "chat" && chat.active) {
                root.chatSent = true
                chat.send("check the system state")
            }
            // Card Q10b: `--demo --prompts batch|clarify|approval` stages the
            // same fixture prompts as the capture, once the canned turn is in.
            if (root.demo && root.promptsWanted.length > 0 && root.promptStage < 2
                    && root.chatSent && root.loadedScreen === "chat" && chat.active
                    && !chat.turning && chat.rowIds.length >= 2) {
                root.pumpPrompts()
            }
        }
    }

    // ── argv ──
    function argAfter(flag, offset) {
        const args = Qt.application.arguments
        const i = args.indexOf(flag)
        return (i < 0 || i + offset >= args.length) ? "" : args[i + offset]
    }

    // Card Q2 `--demo`: the same fixtures and shell, but interactive — no
    // capture, no watchdog, no exit. The window follows the nav rail /
    // shortcuts (shell.currentScreen) and keeps every fixture armed.
    readonly property bool demo: Qt.application.arguments.indexOf("--demo") >= 0
    readonly property string targetScreen: demo ? shell.currentScreen
                                                : argAfter("--screenshot", 1)
    readonly property string outPath: argAfter("--screenshot", 2)
    // Card Q3: `--open-task <id>` (kanban only) opens that task's drill-in
    // detail before the capture, for the detail-open screenshot.
    readonly property string openTask: argAfter("--open-task", 1)
    // Q6: `--overlay palette|switcher` opens that popup before the capture.
    readonly property string overlay: argAfter("--overlay", 1)
    // Kanban confirm: `--confirm <Action>` (with --open-task) opens that
    // action's confirm prompt on the drill-in before the capture.
    readonly property string confirmWanted: argAfter("--confirm", 1)
    property bool confirmStaged: false
    // t_83fc458a: `--board-filter` (kanban only) opens the board filter (the
    // same command Alt+F runs) before the capture.
    readonly property bool boardFilterWanted: Qt.application.arguments.indexOf("--board-filter") >= 0
    property bool boardFilterStaged: false
    // t_5bc81ab7: `--inbox` (kanban only) shows the Inbox tab before the capture.
    readonly property bool inboxWanted: Qt.application.arguments.indexOf("--inbox") >= 0
    property bool inboxStaged: false
    // t_beb2a1fe: `--inbox-boards` opens the Inbox boards checklist and
    // `--tab-chooser` opens the tab chooser (kanban only).
    readonly property bool inboxBoardsWanted: Qt.application.arguments.indexOf("--inbox-boards") >= 0
    readonly property bool tabChooserWanted: Qt.application.arguments.indexOf("--tab-chooser") >= 0
    property bool inboxBoardsStaged: false
    property bool tabChooserStaged: false
    // t_de2f93d2: `--open-inbox` (kanban, with --inbox) opens the first Inbox
    // card's detail (the row click's seam) before the capture.
    readonly property bool openInboxWanted: Qt.application.arguments.indexOf("--open-inbox") >= 0
    property bool openInboxStaged: false
    // t_dbe4f8c9: `--settings-section <id>` (settings only) selects that
    // section before the capture (the Kanban switch's screenshot).
    readonly property string settingsSectionWanted: argAfter("--settings-section", 1)
    property bool settingsSectionStaged: false
    // Card Q10: `--prompts approval|clarify` (chat only, see pumpPrompts).
    readonly property string promptsWanted: argAfter("--prompts", 1)
    // `--thinking` (chat only): capture the live turn indicator mid-turn,
    // while the fixture's tool still runs.
    readonly property bool thinkingWanted: Qt.application.arguments.indexOf("--thinking") >= 0
    // Card t_3db6ec4f: `--pipeline` (chat only) captures the terminal
    // pipeline fixture turn (`cd x && make 2>&1 | tee log | grep ERR`).
    readonly property bool pipelineWanted: Qt.application.arguments.indexOf("--pipeline") >= 0
    // `--auth-stale` (chat only): raise the auth-expired banner (token mode
    // offers the refresh action) before the capture.
    readonly property bool authStaleWanted: Qt.application.arguments.indexOf("--auth-stale") >= 0
    property bool authStaleStaged: false
    // Card Q11: `--slash <text>` stages a composer prefix (e.g. "/") and
    // waits for the slash popup to open on it (chat only).
    readonly property string slashWanted: argAfter("--slash", 1)
    property bool slashStaged: false
    // Card t_394fe281: `--draft-lines <n>` (chat only) stages an n-line
    // draft ("line 1" .. "line n") and waits until the composer overflows
    // its capped height, so the capture shows the scrolled field.
    readonly property int draftLines: parseInt(argAfter("--draft-lines", 1)) || 0
    property bool draftStaged: false
    // Q23: `--picker model|reasoning` (chat only) opens that picker over the
    // composer and waits until it is on screen.
    readonly property string pickerWanted: argAfter("--picker", 1)
    property bool pickerStaged: false
    property int promptStage: 0
    // Card t_01bee4c7: `--keys <list>` (chat only) sends keys through the shell
    // sink once the turn has settled, after the transcript takes focus. Names:
    // up down home end k j enter space esc ctrl-o w, comma-separated. e.g.
    // `--keys up,up,enter` focuses the second-newest row and expands it.
    readonly property string keysWanted: argAfter("--keys", 1)
    property bool keysSent: false

    function keyFor(name) {
        switch (name) {
        case "up": return { key: Qt.Key_Up, mods: 0, text: "" }
        case "down": return { key: Qt.Key_Down, mods: 0, text: "" }
        case "k": return { key: Qt.Key_K, mods: 0, text: "k" }
        case "j": return { key: Qt.Key_J, mods: 0, text: "j" }
        case "home": return { key: Qt.Key_Home, mods: 0, text: "" }
        case "end": return { key: Qt.Key_End, mods: 0, text: "" }
        case "enter": return { key: Qt.Key_Return, mods: 0, text: "\r" }
        case "space": return { key: Qt.Key_Space, mods: 0, text: " " }
        case "esc": return { key: Qt.Key_Escape, mods: 0, text: "" }
        case "ctrl-o": return { key: Qt.Key_O, mods: Qt.ControlModifier, text: "\u000f" }
        case "w": return { key: Qt.Key_W, mods: 0, text: "w" }
        // t_4379e8a5: O maximizes the open detail's live worker log.
        case "o": return { key: Qt.Key_O, mods: 0, text: "o" }
        default: return null
        }
    }

    function sendKeys() {
        const names = keysWanted.split(",")
        for (let i = 0; i < names.length; ++i) {
            const k = keyFor(names[i].trim())
            if (k === null)
                fail("unknown --keys name \"" + names[i] + "\"")
            shell.handleKey(k.key, k.mods, k.text)
        }
        keysSent = true
    }

    // Q10 capture stages: 0 = not sent, 1 = all three fixture prompts pending
    // (answer the other two), 2 = the wanted prompt alone. Returns true when
    // it is alone. Card Q10b: `--prompts batch` keeps the batch clarify.
    function answerBatchForCapture() {
        chat.toggleClarifyChoice("fx-batch-1", "q1", "lint")
        chat.setClarifyText("fx-batch-1", "q2", "fix: x")
        chat.submitClarify("fx-batch-1")
    }

    function pumpPrompts() {
        const wantedId = promptsWanted === "approval" ? "fx-approval-1"
            : promptsWanted === "batch" ? "fx-batch-1" : "fx-clarify-1"
        if (promptStage === 0) {
            promptStage = 1
            chat.startFixturePrompts()
        }
        if (promptStage === 1) {
            if (chat.promptIds.length !== 3)
                return false
            // Card t_517f88be: --demo keeps all three fixtures pending for the
            // keyboard run-through; only the capture pre-answers the others.
            if (root.demo) {
                // nothing to answer
            } else if (promptsWanted === "approval") {
                chat.answerClarify("fx-clarify-1", "main")
                answerBatchForCapture()
            } else if (promptsWanted === "batch") {
                chat.answerApproval("fx-approval-1", "deny")
                chat.answerClarify("fx-clarify-1", "main")
            } else {
                chat.answerApproval("fx-approval-1", "deny")
                answerBatchForCapture()
            }
            promptStage = 2
        }
        lastState = "prompts pending=" + chat.promptIds.length
        return chat.promptIds.length === 1 && chat.promptIds[0] === wantedId
    }
    property bool overlayOpened: false
    property bool taskOpened: false
    property string loadedScreen: ""

    // Card Q11: stage the composer prefix once, then wait for the popup.
    function pumpSlash() {
        if (pageLoader.item === null)
            return false
        if (!slashStaged) {
            slashStaged = true
            pageLoader.item.stageComposer(slashWanted)
        }
        lastState = "slash popup open=" + pageLoader.item.slashPopupOpen
        return pageLoader.item.slashPopupOpen
    }

    function pumpPicker() {
        if (pageLoader.item === null)
            return false
        if (!pickerStaged) {
            pickerStaged = true
            pageLoader.item.openPickerForCapture(pickerWanted)
        }
        lastState = "picker open=" + pageLoader.item.pickerOpen
        return pageLoader.item.pickerOpen
    }

    function pumpDraft() {
        if (pageLoader.item === null)
            return false
        if (!draftStaged) {
            draftStaged = true
            var lines = []
            for (var i = 1; i <= draftLines; ++i)
                lines.push("line " + i)
            pageLoader.item.stageComposer(lines.join("\n"))
        }
        lastState = "draft overflowing=" + pageLoader.item.composerOverflowing
        return pageLoader.item.composerOverflowing
    }

    property bool captured: false
    property bool chatSent: false
    property real readySince: -1
    property string lastState: "starting"

    function fail(message) {
        console.error("screenshot FAILED: " + message)
        Qt.exit(1)
    }

    // The readiness gate per screen: the fixture state the page renders from.
    // Each predicate mirrors what the matching *Smoke.qml waits for first.
    function pageReady() {
        switch (targetScreen) {
        case "chat":
            if (!chat.active)
                return false
            if (!chatSent) {
                chatSent = true
                // `--thinking`: the fixture holds its tool open (see
                // FIXTURE_HOLD_MARKER) so the live indicator is on screen.
                chat.send(thinkingWanted ? "hold the turn"
                                         : pipelineWanted ? "run the pipeline turn"
                                         : "check the system state")
                return false
            }
            if (thinkingWanted) {
                lastState = "chat thinking turning=" + chat.turning
                    + " label=" + chat.thinkingLabel
                return chat.turning && chat.thinkingLabel.indexOf("Running ") === 0
            }
            lastState = "chat turn rows=" + chat.rowIds.length + " turning=" + chat.turning
            if (!(chat.rowIds.length >= 2 && !chat.turning))
                return false
            if (authStaleWanted) {
                if (!authStaleStaged) {
                    authStaleStaged = true
                    app.seedTokenRefreshFixture()
                    chat.startFixtureAuthStale()
                }
                lastState = "chat auth-stale=" + chat.errorAuthStale
                if (!chat.errorAuthStale)
                    return false
            }
            // Card Q10: `--prompts approval|clarify` leaves exactly that
            // prompt on screen (the other one is answered first, so its
            // record row shows in the transcript).
            if (promptsWanted.length > 0 && !pumpPrompts())
                return false
            // Card Q11: `--slash /` stages that text in the composer and
            // waits for the slash popup to open on it.
            if (draftLines > 0 && !pumpDraft())
                return false
            // The transcript's keys need the transcript to hold focus, which
            // needs an active window: ask for both and wait until they land.
            if (keysWanted.length > 0 && !keysSent) {
                if (!pageLoader.item.transcriptFocused) {
                    root.requestActivate()
                    pageLoader.item.focusTranscript()
                    lastState = "chat waiting for transcript focus"
                    return false
                }
                sendKeys()
            }
            if (pickerWanted.length > 0)
                return pumpPicker()
            return slashWanted.length === 0 || pumpSlash()
        case "sessions":
            lastState = "sessions refreshSeq=" + sessions.refreshSeq
            return sessions.refreshSeq >= 1
        case "logs":
            lastState = "logs refreshSeq=" + logs.refreshSeq
            return logs.refreshSeq >= 1
        case "cron":
            lastState = "cron refreshSeq=" + cron.refreshSeq + " rows=" + cron.rowIds.length
            return cron.refreshSeq >= 1 && cron.rowIds.length > 0
        case "kanban":
            lastState = "kanban boards=" + kanban.boardIds.length + " refreshSeq=" + kanban.refreshSeq
            if (!(kanban.boardIds.length >= 2 && kanban.refreshSeq >= 1))
                return false
            if (root.openTask.length === 0 && root.openInboxStaged) {
                lastState = "kanban inbox detail " + kanban.detailTitle + " busy=" + kanban.detailBusy
                return pageLoader.item !== null && pageLoader.item.drillDepth === 2
                       && kanban.detailTitle.length > 0 && !kanban.detailBusy
            }
            if (root.openTask.length === 0)
                return true
            lastState = "kanban detail " + kanban.detailTitle + " busy=" + kanban.detailBusy
            if (!(pageLoader.item !== null && pageLoader.item.drillDepth === 2
                  && kanban.detailTitle.length > 0 && !kanban.detailBusy))
                return false
            // t_4379e8a5: `--keys o` maximizes the live log; the capture waits
            // for the first poll and the pinned newest line.
            if (root.keysWanted.split(",").indexOf("o") >= 0) {
                if (!root.keysSent) {
                    root.sendKeys()
                    return false
                }
                lastState = "live log maximized=" + kanban.logMaximized + " rev=" + kanban.logRev
                // The first poll's line is on screen (the window may fit the
                // whole fixture log, so no scroll gate here).
                return kanban.logMaximized && kanban.logRev >= 1
                       && kanban.logText.indexOf("live tick 1") >= 0
            }
            // t_d9c20e3c: `--keys w` opens the worker view once the detail is
            // up; the capture waits until the fixture worker's tool output lands.
            if (root.keysWanted.length > 0) {
                if (!root.keysSent) {
                    root.sendKeys()
                    return false
                }
                const worker = pageLoader.item.worker
                lastState = "worker view " + worker.status + " rows=" + worker.rowIds.length
                return worker.watching && worker.rowTerminals.join("").indexOf("analytics ok") >= 0
            }
            return true
        case "settings":
            lastState = "settings categories=" + config.categories.length
            return config.categories.length > 0
        case "analytics":
            lastState = "analytics armed"
            return true
        case "connect":
            lastState = "connect page"
            return true
        }
        return false
    }

    // Arm every fixture BEFORE the page instantiates (SettingsSmoke/LogsSmoke
    // parity): the page's activate/refresh then run against the fixture.
    Component.onCompleted: {
        const index = shell.screenIds.indexOf(targetScreen)
        if (index < 0) {
            fail("unknown screen " + targetScreen)
            return
        }
        chat.startFixture()
        sessions.startSessionsmoke()
        logs.startLogssmoke()
        cron.startCronsmoke()
        kanban.startKanbansmoke()
        analytics.startAnalyticssmoke()
        config.startConfigFixture()
        modelSettings.startModelFixture()
        providers.startProvidersFixture()
        toolsets.startToolsetsFixture()
        envKeys.startKeysFixture()
        skills.startSkillsFixture()
        shell.navTo(index)
        showScreen(targetScreen)
    }

    // Load the page for a screen id (demo: on every navigation).
    function showScreen(id) {
        loadedScreen = id
        pageLoader.sourceComponent = pages[id] || null
    }

    Connections {
        target: shell
        enabled: root.demo
        function onStateChanged() {
            if (shell.currentScreen !== root.loadedScreen)
                root.showScreen(shell.currentScreen)
        }
    }

    Component {
        id: chatPage
        ChatScreen {}
    }
    Component {
        id: sessionsPage
        SessionsScreen {}
    }
    Component {
        id: connectPage
        ConnectScreen {}
    }
    Component {
        id: logsPage
        LogsScreen {}
    }
    Component {
        id: cronPage
        CronScreen {}
    }
    Component {
        id: kanbanPage
        KanbanScreen {}
    }
    Component {
        id: settingsPage
        SettingsScreen {}
    }
    Component {
        id: analyticsPage
        AnalyticsScreen {}
    }

    readonly property var pages: ({
        "chat": chatPage,
        "sessions": sessionsPage,
        "connect": connectPage,
        "logs": logsPage,
        "cron": cronPage,
        "kanban": kanbanPage,
        "settings": settingsPage,
        "analytics": analyticsPage
    })

    // Key sink (demo): every raw key goes to shell.handleKey, as in main.qml.
    // The page and the rail sit INSIDE it so keys from a focused page bubble
    // up to the sink. Capture mode ignores keys (no effect on the grab).
    // A Pane (a Control) rather than an Item: only Controls carry the palette
    // and font that the stock-looking Labels inside the pages inherit.
    Pane {
        id: keyRoot
        anchors.fill: parent
        focus: true
        padding: 0
        background: null
        font.family: Theme.fontFamily
        font.pixelSize: Theme.fontDefault
        palette.window: Theme.colorBackground
        palette.windowText: Theme.colorText
        palette.text: Theme.colorText
        palette.base: Theme.colorSurface
        palette.alternateBase: Theme.colorSurfaceAlt
        palette.button: Theme.colorControlFill
        palette.buttonText: Theme.colorText
        palette.highlight: Theme.colorAccent
        palette.highlightedText: Theme.colorTextOnAccent
        palette.placeholderText: Theme.colorTextDim
        palette.mid: Theme.colorBorder
        palette.toolTipBase: Theme.colorTooltipBackground
        palette.toolTipText: Theme.colorTooltipText

        Keys.onPressed: (event) => {
            if (shell.handleKey(event.key, event.modifiers, event.text))
                event.accepted = true
        }

        NavRail {
            id: rail
            anchors {
                top: parent.top
                bottom: parent.bottom
                left: parent.left
            }
            screenIds: shell.screenIds
            screenLabels: shell.screenLabels
            screenHints: shell.screenHints
            screenShortLabels: shell.screenShortLabels
            currentScreen: shell.currentScreen
            collapsed: shell.railCollapsed
            connectionState: shell.connectionState(chat.gatewayLabel)
            profileName: app.connectedName
            onNavRequested: (index) => shell.navTo(index)
            onToggleRequested: shell.toggleRail()
        }

        // grabToImage() renders the content item only: the window's clear color
        // is not part of that grab, so uncovered pixels were written out as
        // transparent black. Paint the theme background under the page so the
        // capture shows what the window shows.
        Rectangle {
            anchors.fill: parent
            color: Theme.colorBackground
            z: -1
        }

        Loader {
            id: pageLoader
            anchors {
                top: parent.top
                bottom: parent.bottom
                left: rail.right
                right: parent.right
            }
        }

        // Modal command palette overlay (demo: `?` opens it, as in main.qml).
        Palette {
            anchors.fill: parent
        }

        // Card Q6 session switcher overlay (Ctrl+K, as in main.qml).
        SessionSwitcher {
            anchors.fill: parent
        }
    }

    // Q6: the switcher's rows come from the chat registry, as in main.qml.
    Connections {
        target: chat
        function onChatChanged() {
            const items = []
            for (let i = 0; i < chat.sessionIds.length; ++i) {
                items.push({
                    id: chat.sessionIds[i],
                    title: chat.sessionTitles[i],
                    updated: Number(chat.sessionUpdated[i])
                })
            }
            shell.setSwitcherSessions(JSON.stringify(items), chat.storedId)
        }
    }

    // Poll the readiness gate; once it holds for a short settle window, grab.
    Timer {
        interval: 50
        running: !root.demo
        repeat: true
        onTriggered: {
            if (root.captured)
                return
            if (!root.pageReady()) {
                // Card Q3: open the requested task once the board is up.
                if (root.targetScreen === "kanban" && root.openTask.length > 0
                        && !root.taskOpened && pageLoader.item !== null
                        && pageLoader.item.drillDepth === 1
                        && kanban.boardIds.length >= 2 && kanban.refreshSeq >= 1) {
                    root.taskOpened = true
                    pageLoader.item.openTaskDetail(root.openTask)
                }
                root.readySince = -1
                return
            }
            if (root.targetScreen === "settings" && root.settingsSectionWanted.length > 0
                    && !root.settingsSectionStaged && pageLoader.item !== null) {
                root.settingsSectionStaged = true
                settings.setActiveSection(root.settingsSectionWanted)
                root.readySince = -1
                return
            }
            // Kanban confirm (`--confirm Archive`): raise the prompt once the
            // drill-in is up, then capture it.
            if (root.targetScreen === "kanban" && root.inboxWanted
                    && !root.inboxStaged && pageLoader.item !== null) {
                root.inboxStaged = true
                // `--inbox-boards` with `--inbox` opens the Inbox checklist too.
                pageLoader.item.command(root.inboxBoardsWanted ? "kanban.inbox_boards"
                                                               : "kanban.inbox_show")
                root.readySince = -1
                return
            }
            if (root.targetScreen === "kanban" && root.tabChooserWanted
                    && !root.tabChooserStaged && pageLoader.item !== null) {
                root.tabChooserStaged = true
                pageLoader.item.command("kanban.tab_chooser")
                root.readySince = -1
                return
            }
            if (root.targetScreen === "kanban" && root.openInboxWanted
                    && root.inboxStaged && !root.openInboxStaged
                    && pageLoader.item !== null && kanban.inboxIds.length > 0) {
                root.openInboxStaged = true
                pageLoader.item.openInboxCard(0)
                root.readySince = -1
                return
            }
            if (root.targetScreen === "kanban" && root.boardFilterWanted
                    && !root.boardFilterStaged && pageLoader.item !== null) {
                root.boardFilterStaged = true
                pageLoader.item.command("kanban.board_filter")
                root.readySince = -1
                return
            }
            if (root.confirmWanted.length > 0 && !root.confirmStaged) {
                root.confirmStaged = true
                pageLoader.item.detailPage.pressAction(root.confirmWanted)
                root.readySince = -1
                return
            }
            // Q6 overlays (`--overlay palette|switcher`): open the popup
            // through the registry once the chat is ready, then grab it.
            if (root.overlay.length > 0) {
                if (!root.overlayOpened) {
                    root.overlayOpened = true
                    root.readySince = -1
                    if (root.overlay === "palette")
                        shell.handleKey(Qt.Key_Question, 0, "?")
                    else if (root.overlay === "switcher")
                        shell.handleKey(Qt.Key_K, Qt.ControlModifier, "k")
                    return
                }
                const open = root.overlay === "palette" ? shell.paletteOpen : shell.switcherOpen
                if (!open) {
                    root.readySince = -1
                    return
                }
            }
            if (root.readySince < 0)
                root.readySince = Date.now()
            if (Date.now() - root.readySince < 400)
                return
            root.captured = true
            root.contentItem.grabToImage(function(result) {
                if (result.saveToFile(root.outPath)) {
                    console.log("screenshot ok: " + root.outPath)
                    Qt.exit(0)
                } else {
                    root.captured = false
                    root.fail("could not write " + root.outPath)
                }
            })
        }
    }

    // Watchdog: a readiness gate that never holds fails loudly with the last
    // observed state instead of hanging.
    Timer {
        interval: 15000
        running: !root.demo
        onTriggered: root.fail("timed out waiting for '" + root.targetScreen
                               + "' to render (" + root.lastState + ")")
    }
}
