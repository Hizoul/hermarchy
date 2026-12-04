// Root window, card T6: keyboard-first shell — nav rail + screen stack +
// the modal `?` command palette. The single key sink is keyRoot's
// Keys.onPressed forwarding RAW events to shell.handleKey; no QML element
// maps a key to an action (AGENTS.md), so the palette always reflects the
// real registry. Colors come exclusively from the Theme singleton tokens.
//
// Card-T7 pieces kept as-is: the `App` bridge object and its pumpEvents
// Timer; the connect screen renders as the "connect" stack page.
import QtQuick
import QtQuick.Controls

import click.mmb2.hermarchy 1.0

ApplicationWindow {
    id: root
    visible: true
    // Q7: 1100x750 by default, never below 640x480; a saved geometry is
    // restored in Component.onCompleted below.
    height: 750
    width: 1100
    minimumWidth: 640
    minimumHeight: 480
    title: windowTitle()
    color: Theme.colorBackground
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

    // ── Q7 window state ──────────────────────────────────────────────────
    // The last WINDOWED geometry (a maximized window reports the screen size,
    // so the restore size is remembered only while Windowed).
    property var geo: ({})

    function rememberGeometry() {
        if (root.visibility === Window.Windowed)
            geo = { x: root.x, y: root.y, width: root.width, height: root.height }
    }

    // Debounced: geometry and shell-state changes restart one timer; the
    // Rust side writes the file (no-op in selftest, which never persists).
    function scheduleSave() {
        saveTimer.restart()
    }

    function persistWindow() {
        if (shell.selftest)
            return
        rememberGeometry()
        const state = Object.assign({}, geo,
                                    { maximized: root.visibility === Window.Maximized })
        shell.persistWindowGeometry(JSON.stringify(state))
    }

    onXChanged: { rememberGeometry(); scheduleSave() }
    onYChanged: { rememberGeometry(); scheduleSave() }
    onWidthChanged: { rememberGeometry(); scheduleSave() }
    onHeightChanged: { rememberGeometry(); scheduleSave() }
    onVisibilityChanged: { rememberGeometry(); scheduleSave(); reportActive() }
    onActiveChanged: reportActive()
    onClosing: persistWindow()

    // Q8: the notification gate learns whether the window is in front. A
    // minimized window counts as inactive whatever `active` says.
    function reportActive() {
        shell.setWindowActive(root.active && root.visibility !== Window.Minimized)
    }

    Timer {
        id: saveTimer
        interval: 600
        repeat: false
        onTriggered: root.persistWindow()
    }

    // Restore order: zoom first (every token binding reads it), then the
    // geometry. The screen + rail come from the Shell's own restore.
    Component.onCompleted: {
        Theme.setZoomPercent(shell.zoomPercent)
        root.reportActive()
        const saved = shell.savedGeometryJson()
        if (saved !== "") {
            const g = JSON.parse(saved)
            root.width = Math.max(root.minimumWidth, g.width)
            root.height = Math.max(root.minimumHeight, g.height)
            if (g.x !== undefined && g.y !== undefined) {
                root.x = g.x
                root.y = g.y
            }
            geo = { x: g.x, y: g.y, width: root.width, height: root.height }
            if (g.maximized)
                root.visibility = Window.Maximized
        }
    }

    // Title: "Hermes — <screen or chat title> — <profile>".
    function windowTitle() {
        const profile = app.connectedName !== "" ? app.connectedName : qsTr("no profile")
        let screen = shell.currentLabel
        if (shell.currentScreen === "chat" && chat.title !== "")
            screen = chat.title
        return qsTr("Hermarchy") + " \u2014 " + screen + " \u2014 " + profile
    }

    // Q7 zoom and rail/screen changes both arrive as shell state: mirror the
    // zoom into the Theme tokens and schedule a state save.
    Connections {
        target: app
        // A successful refresh (or any connect) clears the stale chat
        // credential; re-attach the chat to the selected profile.
        function onConnectFinished(ok) {
            if (ok && chat.errorAuthStale)
                chat.activate("")
        }
    }

    Connections {
        target: shell
        function onStateChanged() {
            Theme.setZoomPercent(shell.zoomPercent)
            root.scheduleSave()
        }
        function onRefreshRequested() {
            root.refreshCurrent()
        }
    }

    // F5 / Ctrl+R: reload the current screen through its own bridge. Connect
    // has nothing to reload (its state is the connection itself).
    function refreshCurrent() {
        switch (shell.currentScreen) {
        case "chat": chat.reloadSessions(); break
        case "sessions": sessions.refresh(); break
        case "logs": logs.refresh(); break
        case "cron": cron.refresh(); break
        case "kanban": kanban.refresh(); break
        case "analytics": analytics.refresh(); break
        case "settings":
            switch (settings.activeSection) {
            case "config": config.refresh(); break
            case "model": modelSettings.refresh(false); break
            case "toolsets": toolsets.refresh(); break
            case "skills": skills.refresh(); break
            case "plugins": plugins.refresh(); break
            case "mcp": mcp.refresh(); break
            case "providers": providers.refresh(); break
            case "keys": envKeys.refresh(); break
            default: break
            }
            break
        default: break
        }
    }

    // The rail's "connect" entry (the status indicator's click target).
    function connectIndex() {
        for (let i = 0; i < shell.screenIds.length; ++i) {
            if (shell.screenIds[i] === "connect")
                return i
        }
        return 0
    }

    App {
        id: app
        Component.onCompleted: app.markQmlReady()
    }

    Shell {
        id: shell
    }

    // Card T8 chat bridge: ONE instance for the whole app (owned here, not
    // per page) — the transcript + engine survive screen switches; the chat
    // page plus the chatsmoke driver both bind to it.
    Chat {
        id: chat
    }

    // Card E1.2 sessions bridge: ONE instance for the whole app (chat
    // parity); the SessionsScreen page binds to it.
    Sessions {
        id: sessions
    }

    // Card E1.4 logs bridge: ONE instance for the whole app (chat parity);
    // the LogsScreen page binds to it.
    Logs {
        id: logs
    }

    // Card E2.2 cron bridge: ONE instance for the whole app (chat parity);
    // the CronScreen page binds to it.
    Cron {
        id: cron
    }

    // Card E2.4 kanban bridge: ONE instance for the whole app (chat
    // parity); the KanbanScreen page binds to it.
    Kanban {
        id: kanban
    }

    // Card E4.3 analytics bridge: ONE instance for the whole app (chat
    // parity); the AnalyticsScreen page binds to it.
    Analytics {
        id: analytics
    }

    // Card E3.4 settings shell bridge: ONE instance for the whole app
    // (chat parity); the SettingsScreen page binds to it (section
    // registry + active section — no REST of its own).
    Settings {
        id: settings
    }

    // Card E3.4 config section bridge: ONE instance for the whole app
    // (chat parity); the settings/config.qml page binds to it.
    Config {
        id: config
    }

    // Card E3.10 plugins section bridge: ONE instance for the whole app
    // (chat parity); the settings/plugins.qml page binds to it.
    Plugins {
        id: plugins
    }

    // Mobile #419 MCP servers section bridge: ONE instance for the whole app
    // (chat parity); the settings/mcp.qml page binds to it.
    Mcp {
        id: mcp
    }

    // Card E3.6 model section bridge: ONE instance for the whole app (chat
    // parity); the settings/model.qml page binds to it. `ModelSettings`
    // (not `Model`, which collides with the delegate `model` context).
    ModelSettings {
        id: modelSettings
    }

    // Card E3.8 providers bridge: ONE instance for the whole app (chat
    // parity); the settings/providers.qml page binds to it.
    Providers {
        id: providers
    }

    // Card E3.7 toolsets bridge: ONE instance for the whole app (chat
    // parity); the settings/toolsets.qml page (list + drill-in detail)
    // binds to it.
    Toolsets {
        id: toolsets
    }

    // Card E3.5 keys bridge: ONE instance for the whole app (chat parity);
    // the settings/keys.qml page binds to it. `EnvKeys` (not `Keys`, which
    // collides with QtQuick's Keys attached property).
    EnvKeys {
        id: envKeys
    }

    // Card E3.9 skills bridge: ONE instance for the whole app (config
    // parity); the settings/skills.qml page binds to it.
    Skills {
        id: skills
    }

    // Engine results arrive on an mpsc channel; the pump applies them to the
    // Rust properties on the GUI thread (all Qt mutations stay on this
    // thread — cxx-qt requires the owning thread).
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
            shell.pumpAlerts()
        }
    }

    // Card-T10 theme watcher: re-stat the Omarchy state files every 2 s and
    // re-resolve when they changed (one paletteChanged emission re-reads
    // every token binding). Offscreen selftest drives swaps through the
    // debug invokables instead — the seeded fixture state must not be
    // racy against the replay.
    Timer {
        interval: 2000
        running: !shell.selftest
        repeat: true
        onTriggered: Theme.poll()
    }

    // Key sink: raw key events reach here from any focused item that does
    // not consume them (bubble), or directly while the shell root holds
    // focus. Consumed events must be marked accepted so nothing else acts.
    Item {
        id: keyRoot
        anchors.fill: parent
        focus: true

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
            onConnectRequested: shell.navTo(root.connectIndex())
        }

        // App-wide connection-lost notice (mobile 80c7d295 OfflineBanner):
        // shown after a short delay while a connected profile is unhealthy.
        // The connecting phase is not an outage and stays quiet.
        property bool offlineNoticeShown: false
        readonly property bool gatewayUnhealthy: app.connectedName !== ""
            && chat.gatewayLabel !== "connected" && chat.gatewayLabel !== "connecting"
        onGatewayUnhealthyChanged: {
            if (gatewayUnhealthy) {
                offlineDelay.restart()
            } else {
                offlineDelay.stop()
                offlineNoticeShown = false
            }
        }
        Timer {
            id: offlineDelay
            interval: 1500
            repeat: false
            onTriggered: keyRoot.offlineNoticeShown = keyRoot.gatewayUnhealthy
        }
        Rectangle {
            id: offlineBanner
            z: 2
            visible: keyRoot.offlineNoticeShown && keyRoot.gatewayUnhealthy
            anchors {
                top: stack.top
                left: stack.left
                right: stack.right
            }
            height: visible ? Math.max(offlineText.implicitHeight, refreshNow.implicitHeight) + Theme.spaceXs * 2 : 0
            color: Theme.colorWarningContainer

            Text {
                id: offlineText
                anchors {
                    left: parent.left
                    right: refreshNow.visible ? refreshNow.left : parent.right
                    verticalCenter: parent.verticalCenter
                    leftMargin: Theme.spaceMd
                    rightMargin: Theme.spaceMd
                }
                elide: Text.ElideRight
                text: chat.gatewayLabel === "auth_expired"
                    ? qsTr("Sign-in expired. Re-authenticate from Connect.")
                    : (chat.gatewayLabel === "reauthenticating"
                        ? qsTr("Re-authenticating…")
                        : (chat.gatewayLabel === "reconnecting"
                            ? qsTr("Reconnecting to the gateway…")
                            : qsTr("Connection lost. The gateway is unreachable.")))
                color: Theme.colorOnWarning
                font.family: Theme.fontFamily
                font.pixelSize: Theme.fontSmall
            }

            // Token mode only (app.tokenRefreshAllowed): refresh where the
            // sign-in expiry is shown; the engine runs refresh_saved.
            HButton {
                id: refreshNow
                anchors {
                    right: parent.right
                    verticalCenter: parent.verticalCenter
                    rightMargin: Theme.spaceMd
                }
                visible: chat.gatewayLabel === "auth_expired" && app.tokenRefreshAllowed
                enabled: !app.busy
                text: qsTr("Refresh session token")
                onClicked: app.refreshSaved(app.connectedConnection)
            }
        }

        // StackView keyed on the registry's screen id — rail, palette and
        // this stack all derive from the ONE screens table (no drift).
        StackView {
            id: stack
            anchors {
                top: parent.top
                bottom: parent.bottom
                left: rail.right
                right: parent.right
            }

            property string shown: ""

            Component {
                id: chatPage
                ChatScreen {}
            }
            Component {
                id: connectPage
                ConnectScreen {}
            }
            Component {
                id: sessionsPage
                SessionsScreen {}
            }
            // Card E1.4 logs page.
            Component {
                id: logsPage
                LogsScreen {}
            }
            // Card E2.2 cron page.
            Component {
                id: cronPage
                CronScreen {}
            }
            // Card E2.4 kanban page.
            Component {
                id: kanbanPage
                KanbanScreen {}
            }
            // Card E3.4 settings shell page.
            Component {
                id: settingsPage
                SettingsScreen {}
            }
            // Card E4.3 analytics page.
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

            function ensurePage() {
                if (shown === shell.currentScreen)
                    return
                shown = shell.currentScreen
                replace(pages[shown])
                // A page whose focused child got replaced leaves the window
                // focus-less; hand focus back to the shell key sink so the
                // keyboard stays in control (Tab re-enters the page).
                keyRoot.forceActiveFocus()
            }
            Component.onCompleted: stack.ensurePage()

            Connections {
                target: shell
                function onStateChanged() {
                    stack.ensurePage()
                }
            }
        }

        // Modal command palette overlay — Shell owns query buffer and the
        // row selection; this only renders registry-derived state.
        Palette {
            anchors.fill: parent
        }

        // Card Q6 session switcher (Ctrl+K): the same modal shape as the
        // palette; Shell owns the query, the selection and the filtering.
        SessionSwitcher {
            anchors.fill: parent
        }

        // Modal popups take the keys: when one opens, the key sink (not a
        // focused composer) receives the typed query characters.
        Connections {
            target: shell
            function onStateChanged() {
                if (shell.paletteOpen || shell.switcherOpen)
                    keyRoot.forceActiveFocus()
            }
        }

        // Card-T6 offscreen replay driver, instantiated ONLY in selftest
        // mode; it drives shell.handleKey with synthetic Qt key codes.
        Loader {
            anchors.fill: parent
            active: shell.selftest
            source: "Selftest.qml"
        }
    }

    // Qt-side plumbing for Shell's typed lifecycle signals: cxx has no static
    // C++ member bindings (traced, card T6), so quit / selftest-completion
    // arrive as signals; QQmlApplicationEngine exits the app on Qt.quit().
    Connections {
        target: shell
        function onQuitRequested() { Qt.quit() }
        function onSelftestDone() { Qt.quit() }
        // Q6: Ctrl+N starts a fresh chat; the switcher or Alt+Up/Down
        // resumes a stored session on the chat bridge.
        function onNewChatRequested() { chat.newSession() }
        function onOpenSessionRequested(sessionId) { chat.openSession(sessionId) }
        // Q8c: a notification click opens the kanban task (the shell already
        // switched to the kanban screen).
        function onKanbanTaskRequested(board, taskId) {
            kanban.selectBoard(board)
            kanban.openTask(taskId)
        }
    }

    // Q6: the switcher's rows come from the chat registry. Pushed on every
    // chat change; the shell ignores unchanged data.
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

    // Selftest watchdog: if the replay driver never finishes (broken load, a
    // hung step), fail loudly instead of hanging the smoke forever.
    Timer {
        interval: 10000
        running: shell.selftest
        onTriggered: shell.finishSelftest(
            true,
            "selftest FAILED: watchdog timeout — the replay driver never finished")
    }
}