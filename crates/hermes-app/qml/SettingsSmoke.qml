// Card E3.4 settings smoke driver (`--settingssmoke`): the offscreen
// pipeline smoke against the IN-MEMORY canned config fixture (no sockets,
// no stores) — LogsSmoke/SessionsSmoke/CronSmoke discipline. The REAL
// SettingsScreen (section list + Loader) and its config page are
// instantiated (after the fixture arms) so the real bridges, rows and
// state views genuinely run; the driver only pumps and advances a step
// machine. Every check appends to the report; the verdict rides
// settings.finishSettingsmoke → settingsmokeFinish → Qt.quit(), and
// main.rs consumes the SETTINGSMOKE_* statics.
//
// What the canned flow asserts (card step 4 fixtures):
// 1. the fixture schema+config load renders category-grouped rows + the
//    "Other" tab for the uncovered path;
// 2. a field edit + Save PUTs api/config with ONLY the changed key, then
//    clears the pending flag;
// 3. the raw editor round-trips: load → edit → Save PUTs api/config/raw;
// 4. an invalid raw save KEEPS the editor content and surfaces the error;
// 5. section selection resolves through the Rust-owned registry (the
//    sole `config` row today — proves the switch mechanics a second
//    E3.x section card will exercise for real once it lands).
import QtQuick
import QtQuick.Controls

import com.m57.rustyhermes 1.0

ApplicationWindow {
    id: root
    width: 960
    height: 640
    visible: false
    color: Theme.colorBackground

    // The shell bridge the page binds (gotoScreen path); inert here.
    Shell {
        id: shell
    }

    Settings {
        id: settings
    }

    Config {
        id: config
    }

    Providers {
        id: providers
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
        report.push("settingssmoke: shell registry + config + providers fixtures, in-memory")
        config.startConfigFixture()
        providers.startProvidersFixture()
        // The fixtures are armed BEFORE the page instantiates: the page's
        // activate/refresh then run against the fixtures (LogsSmoke parity).
        pageLoader.active = true
        step = -1
    }

    Loader {
        id: pageLoader
        anchors.fill: parent
        active: false
        sourceComponent: SettingsScreen {
            anchors.fill: parent
        }
    }

    property int step: -1
    property int lastSeq: 0

    Timer {
        id: driver
        interval: 30
        running: true
        repeat: true
        onTriggered: {
            config.pumpConfig()
            providers.pumpProviders()
            root.advance()
        }
    }

    function advance() {
        switch (root.step) {
        case -1: {
            // The shell registry: config, plugins, then providers.
            check(settings.sectionIds.length === 3
                  && settings.sectionIds[0] === "config"
                  && settings.sectionIds[1] === "plugins"
                  && settings.sectionIds[2] === "providers",
                  "section registry carries config, plugins, providers in order",
                  settings.sectionIds.join(","))
            check(settings.activeSection === "config",
                  "config is the default landing section", settings.activeSection)
            check(settings.sectionPage.indexOf("qml/settings/config.qml") !== -1,
                  "the active page resolves through the registry", settings.sectionPage)
            // Wait for the first fixture snapshot.
            if (config.refreshSeq < 1 || config.rowKeys.length === 0)
                return
            root.step = 0
            return
        }
        case 0: {
            check(config.categories.join(",") === "models,automation,Other",
                  "categories: schema order + a trailing Other tab",
                  config.categories.join(","))
            check(config.activeCategory === "models",
                  "the first schema category lands active", config.activeCategory)
            check(config.rowKeys.length === 2
                  && config.rowKeys[0] === "model.name"
                  && config.rowKeys[1] === "model.temperature",
                  "models rows render key-sorted", config.rowKeys.join(","))
            check(config.rowValues[0] === "claude-sonnet-5",
                  "the saved value renders", config.rowValues[0])
            settings.setActiveSection("config")
            check(settings.activeSection === "config",
                  "reselecting the active section is a no-op (still config)",
                  settings.activeSection)
            config.setActiveCategory("Other")
            root.step = 1
            return
        }
        case 1: {
            if (config.activeCategory !== "Other")
                return
            check(config.rowKeys.length === 1 && config.rowKeys[0] === "legacy_unschema_key",
                  "the Other tab lists the uncovered path", config.rowKeys.join(","))
            config.setActiveCategory("models")
            root.step = 2
            return
        }
        case 2: {
            if (config.activeCategory !== "models")
                return
            // Field edit — changed-keys-only Save.
            config.setField("model.temperature", "0.9")
            root.step = 3
            return
        }
        case 3: {
            if (!config.hasPendingChanges)
                return
            check(config.rowModified[1] === "true",
                  "the edited row carries the modified flag", config.rowModified.join(","))
            root.lastSeq = config.refreshSeq
            config.saveConfig()
            root.step = 4
            return
        }
        case 4: {
            if (config.saving || config.hasPendingChanges)
                return
            check(config.lastWriteCall === "PUT api/config",
                  "Save PUT the exact config path", config.lastWriteCall)
            check(config.toast === "Configuration saved successfully",
                  "the save toast confirms", config.toast)
            check(!config.hasPendingChanges,
                  "pending changes cleared after a successful save", config.hasPendingChanges)
            config.toggleYamlMode()
            root.step = 5
            return
        }
        case 5: {
            // Raw editor load.
            if (!config.yamlMode || config.yamlLoading)
                return
            check(config.yamlText.indexOf("claude-sonnet-5") !== -1,
                  "the raw editor loads the canned YAML", config.yamlText)
            check(config.yamlPath === "/home/fixture/.hermes/config.yaml",
                  "the raw editor carries the config path", config.yamlPath)
            config.setYamlText("model:\n  name: edited-by-smoke\n")
            root.step = 6
            return
        }
        case 6: {
            if (config.yamlText.indexOf("edited-by-smoke") === -1)
                return
            config.saveYamlConfig()
            root.step = 7
            return
        }
        case 7: {
            if (config.yamlSaving)
                return
            check(config.lastWriteCall === "PUT api/config/raw",
                  "YAML Save PUT the exact raw path", config.lastWriteCall)
            check(config.toast === "YAML configuration saved",
                  "the raw save toast confirms", config.toast)
            // Now exercise the failure arm: an invalid raw save keeps the
            // editor content and surfaces the error (never silently
            // dropped — card step 3's explicit requirement).
            config.fixtureSetRawSaveFails(true)
            config.setYamlText("not: [valid")
            root.step = 8
            return
        }
        case 8: {
            if (config.yamlText !== "not: [valid")
                return
            config.saveYamlConfig()
            root.step = 9
            return
        }
        case 9: {
            if (config.yamlSaving)
                return
            if (config.toast === "YAML configuration saved")
                return // still draining the PREVIOUS success toast
            check(config.toast.indexOf("Failed to save YAML") === 0,
                  "an invalid raw save surfaces the error", config.toast)
            check(config.yamlText === "not: [valid",
                  "the editor content survives a failed save", config.yamlText)
            root.step = 10
            return
        }
        case 10: {
            // ── providers section: the shell switches to the registry row ──
            settings.setActiveSection("providers")
            check(settings.activeSection === "providers",
                  "the providers row selects through the registry", settings.activeSection)
            check(settings.sectionPage.indexOf("qml/settings/providers.qml") !== -1,
                  "the providers page resolves through the registry", settings.sectionPage)
            root.step = 11
            return
        }
        case 11: {
            // The page instantiated and its activate/refresh ran.
            if (providers.refreshSeq < 1 || providers.providerIds.length === 0)
                return
            check(providers.providerIds.length === 5 && providers.providerNames[0] === "Anthropic",
                  "provider rows render from the catalog", providers.providerNames.join(","))
            check(providers.providerActions.join(",") === "connect,connect,disconnect,hint,how_to_connect",
                  "each provider row shows its mobile action",
                  providers.providerActions.join(","))
            check(providers.poolProviders.length === 2 && providers.poolLabels[0] === "work"
                  && providers.poolLabels[1] === "(API key 1)",
                  "the credentials pool renders with the unlabelled fallback",
                  providers.poolLabels.join(","))
            providers.startFlow("anthropic")
            root.step = 12
            return
        }
        case 12: {
            if (providers.flowPhase !== "waiting_code" && providers.flowPhase !== "error")
                return
            check(providers.flowPhase === "waiting_code",
                  "pkce start lands on the paste-code step", providers.flowPhase)
            check(providers.flowAuthUrl.indexOf("https://") === 0,
                  "the sign-in URL is the validated https link", providers.flowAuthUrl)
            check(providers.lastCall === "POST api/providers/oauth/anthropic/start",
                  "start POSTs the exact path", providers.lastCall)
            providers.submitCode()
            root.step = 13
            return
        }
        case 13: {
            if (providers.flowError === "")
                return
            check(providers.flowError === "Paste the authorization code first.",
                  "an empty code is refused inline (no request)", providers.flowError)
            check(providers.lastCall === "POST api/providers/oauth/anthropic/start",
                  "the refused submit sent nothing", providers.lastCall)
            providers.setCodeInput("pasted-code")
            providers.submitCode()
            root.step = 14
            return
        }
        case 14: {
            if (providers.flowPhase !== "done")
                return
            check(providers.lastCall === "POST api/providers/oauth/anthropic/submit",
                  "the code is submitted to the exact path", providers.lastCall)
            check(providers.toast === "OAuth connected", "the connect toast confirms", providers.toast)
            check(providers.providerActions[0] === "disconnect",
                  "the catalog reloads after success (now connected)", providers.providerActions[0])
            providers.dismissFlow()
            root.step = 15
            return
        }
        case 15: {
            if (providers.flowPhase !== "idle")
                return
            providers.startFlow("openai-codex")
            root.step = 16
            return
        }
        case 16: {
            if (providers.flowPhase !== "polling")
                return
            check(providers.flowUserCode === "ABCD-1234",
                  "device flow shows the user code", providers.flowUserCode)
            check(providers.flowVerificationUrl.indexOf("https://") === 0,
                  "device flow shows the verification URL", providers.flowVerificationUrl)
            root.step = 17
            return
        }
        case 17: {
            // Two polls: pending, then approved — the cadence stops on approval.
            if (providers.flowPhase !== "done")
                return
            check(providers.lastCall === "GET api/providers/oauth/openai-codex/poll/fixture-session",
                  "the device poll terminates on approval", providers.lastCall)
            providers.dismissFlow()
            root.step = 18
            return
        }
        case 18: {
            if (providers.flowPhase !== "idle")
                return
            providers.startFlow("openai-codex")
            root.step = 19
            return
        }
        case 19: {
            if (providers.flowPhase !== "polling")
                return
            providers.cancelFlow()
            root.step = 20
            return
        }
        case 20: {
            if (providers.flowPhase !== "idle")
                return
            check(providers.lastCall === "DELETE api/providers/oauth/sessions/fixture-session",
                  "cancel DELETEs the session", providers.lastCall)
            providers.startFlow("claude-cli")
            root.step = 21
            return
        }
        case 21: {
            if (providers.flowPhase !== "show_cli")
                return
            check(providers.flowCliCommand === "claude setup-token",
                  "external providers show the CLI command without a request",
                  providers.flowCliCommand)
            providers.dismissFlow()
            root.step = 22
            return
        }
        case 22: {
            if (providers.flowPhase !== "idle")
                return
            providers.disconnect("nous")
            root.step = 23
            return
        }
        case 23: {
            if (providers.toast !== "Disconnected")
                return
            check(providers.lastCall === "DELETE api/providers/oauth/nous",
                  "disconnect DELETEs the exact provider path", providers.lastCall)
            check(providers.providerActions[2] === "connect",
                  "a disconnected provider offers connect again", providers.providerActions[2])
            providers.addCredential("openrouter", "sk-smoke-9876", "smoke")
            root.step = 24
            return
        }
        case 24: {
            if (providers.poolAddedSeq < 1 || providers.poolProviders.length < 3)
                return
            check(providers.lastCall === "POST api/credentials/pool",
                  "pool add POSTs the pool path", providers.lastCall)
            check(providers.poolPreviews[2] === "…9876",
                  "the pool row carries only the masked preview", providers.poolPreviews[2])
            check(providers.poolPreviews.join(",").indexOf("sk-smoke") === -1
                  && providers.poolLabels.join(",").indexOf("sk-smoke") === -1,
                  "the full key never reappears in any row", providers.poolPreviews.join(","))
            providers.removeCredential("openrouter", 1)
            root.step = 25
            return
        }
        case 25: {
            if (providers.poolProviders.length !== 2)
                return
            check(providers.lastCall === "DELETE api/credentials/pool/openrouter/1",
                  "pool remove DELETEs the provider/index path", providers.lastCall)
            check(providers.poolIndexes.join(",") === "0,2",
                  "the removed entry is gone and the rest keep their indexes",
                  providers.poolIndexes.join(","))
            root.step = 26
            root.finish()
            return
        }
        default:
            return
        }
    }

    function finish() {
        var lines = report.join("\n")
        lines += "\n" + report.length + " settings smoke checks, " + failures + " failed"
        settings.finishSettingsmoke(failures > 0, lines)
    }

    // QML watchdog (the Rust-side one in main.rs covers a broken page load).
    Timer {
        interval: 20000
        running: true
        onTriggered: {
            root.report.push("FAIL watchdog timeout — the settings smoke never finished (step " + root.step + ")")
            root.finish()
        }
    }

    Connections {
        target: settings
        function onSettingsmokeFinish() {
            Qt.quit()
        }
    }
}
