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

    Toolsets {
        id: toolsets
    }

    Providers {
        id: providers
    }

    // Card E3.5 keys bridge (the page's `envKeys` resolves to this one).
    EnvKeys {
        id: envKeys
    }

    ModelSettings {
        id: modelSettings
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
        toolsets.startToolsetsFixture()
        providers.startProvidersFixture()
        envKeys.startKeysFixture()
        modelSettings.startModelFixture()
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
    // Ticks to wait for queued engine ops to drain (toolsets leg, case 96).
    property int settle: 0
    property int lastSeq: 0

    Timer {
        id: driver
        interval: 30
        running: true
        repeat: true
        onTriggered: {
            config.pumpConfig()
            toolsets.pumpToolsets()
            modelSettings.pumpModelSettings()
            providers.pumpProviders()
            envKeys.pumpKeys()
            root.advance()
        }
    }

    function advance() {
        switch (root.step) {
        case -1: {
            // The shell registry: config, plugins, then providers.
            check(settings.sectionIds.length === 6
                  && settings.sectionIds[0] === "config"
                  && settings.sectionIds[1] === "model"
                  && settings.sectionIds[2] === "toolsets"
                  && settings.sectionIds[3] === "plugins"
                  && settings.sectionIds[4] === "providers"
                  && settings.sectionIds[5] === "keys",
                  "section registry carries the locked order with toolsets",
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
            root.step = 90
            return
        }
        case 90: {
            // ── toolsets section: the shell switches to the registry row ──
            settings.setActiveSection("toolsets")
            check(settings.activeSection === "toolsets",
                  "the toolsets row selects through the registry", settings.activeSection)
            check(settings.sectionPage.indexOf("qml/settings/toolsets.qml") !== -1,
                  "the toolsets page resolves through the registry", settings.sectionPage)
            root.step = 91
            return
        }
        case 91: {
            // The page instantiated: activate + refresh ran against the fixture.
            if (toolsets.refreshSeq < 1 || toolsets.listRows.length < 3)
                return
            var titles = toolsets.listRows.map(function (r) { return JSON.parse(r).title }).join(",")
            check(titles === "Web,Browser,Terminal",
                  "the list renders toolsets in server order with mobile titles", titles)
            check(toolsets.statusFilter === "all", "the status filter starts at all", toolsets.statusFilter)
            toolsets.setStatusFilter("disabled")
            root.step = 92
            return
        }
        case 92: {
            if (toolsets.listRows.length !== 1)
                return
            check(JSON.parse(toolsets.listRows[0]).title === "Browser",
                  "the disabled filter keeps only the disabled toolset", toolsets.listRows[0])
            toolsets.setStatusFilter("all")
            root.step = 93
            return
        }
        case 93: {
            if (toolsets.listRows.length !== 3)
                return
            // Toggle is optimistic + the PUT goes out; the list re-loads.
            toolsets.toggle("web")
            root.step = 94
            return
        }
        case 94: {
            if (toolsets.lastWriteCall !== "PUT api/tools/toolsets/web")
                return
            check(toolsets.lastWriteBody === "{\"enabled\":false}",
                  "the toggle PUTs exactly {enabled}", toolsets.lastWriteBody)
            check(JSON.parse(toolsets.listRows[0]).enabled === false,
                  "the toggled row reflects the server answer", toolsets.listRows[0])
            toolsets.openDetail("web")
            toolsets.saveEnv("EXA_API_KEY", "   ") // blank: must send nothing
            root.step = 95
            return
        }
        case 95: {
            if (toolsets.detailName !== "web" || toolsets.providerRows.length !== 3)
                return
            var names = toolsets.providerRows.map(function (r) { return JSON.parse(r).name }).join(",")
            check(names === "exa,firecrawl,duckduckgo",
                  "the detail renders the provider matrix in server order", names)
            check(JSON.parse(toolsets.providerRows[0]).expanded === true,
                  "the active provider is expanded by default",
                  toolsets.providerRows[0])
            check(toolsets.activeSearchBackend === "exa" && toolsets.activeExtractBackend === "firecrawl",
                  "the active search/extract backends surface as cues",
                  toolsets.activeSearchBackend + "/" + toolsets.activeExtractBackend)
            root.settle = 0
            root.step = 96
            return
        }
        case 96: {
            // Let the blank save (queued before this) drain through the engine.
            if (root.settle++ < 10)
                return
            check(toolsets.lastWriteCall === "PUT api/tools/toolsets/web",
                  "a blank env save sends no request", toolsets.lastWriteCall)
            toolsets.saveEnv("EXA_API_KEY", "exa-smoke-key")
            root.step = 97
            return
        }
        case 97: {
            if (toolsets.lastWriteCall !== "PUT api/tools/toolsets/web/env")
                return
            check(toolsets.lastWriteBody === "{\"env\":{\"EXA_API_KEY\":\"exa-smoke-key\"}}",
                  "the env save PUTs one {KEY: value} pair", toolsets.lastWriteBody)
            if (toolsets.toast !== "Saved EXA_API_KEY")
                return
            check(JSON.parse(toolsets.providerRows[0]).env_vars[0].is_set === true,
                  "the saved key reads as set after the reload",
                  toolsets.providerRows[0])
            toolsets.requestDeleteEnv("FIRECRAWL_API_KEY")
            root.step = 98
            return
        }
        case 98: {
            if (toolsets.pendingDeleteKey !== "FIRECRAWL_API_KEY")
                return
            check(toolsets.lastWriteCall === "PUT api/tools/toolsets/web/env",
                  "opening the destructive confirm sends nothing", toolsets.lastWriteCall)
            toolsets.cancelDeleteEnv()
            root.step = 99
            return
        }
        case 99: {
            if (toolsets.pendingDeleteKey !== "")
                return
            check(toolsets.lastWriteCall === "PUT api/tools/toolsets/web/env",
                  "cancelling the confirm sends no DELETE", toolsets.lastWriteCall)
            toolsets.requestDeleteEnv("FIRECRAWL_API_KEY")
            root.step = 100
            return
        }
        case 100: {
            if (toolsets.pendingDeleteKey !== "FIRECRAWL_API_KEY")
                return
            toolsets.confirmDeleteEnv()
            root.step = 101
            return
        }
        case 101: {
            if (toolsets.lastWriteCall !== "DELETE api/env")
                return
            check(toolsets.lastWriteBody === "{\"key\":\"FIRECRAWL_API_KEY\"}",
                  "the confirmed clear DELETEs the exact key", toolsets.lastWriteBody)
            if (toolsets.toast !== "Cleared FIRECRAWL_API_KEY")
                return
            toolsets.revealEnv("EXA_API_KEY")
            root.step = 102
            return
        }
        case 102: {
            if (JSON.parse(toolsets.providerRows[0]).env_vars[0].revealed !== "exa-smoke-key")
                return
            check(true, "reveal shows the stored value (UI only)")
            toolsets.hideEnv("EXA_API_KEY")
            root.step = 103
            return
        }
        case 103: {
            if (JSON.parse(toolsets.providerRows[0]).env_vars[0].revealed !== null)
                return
            check(true, "hide drops the revealed value")
            toolsets.selectProvider("firecrawl")
            root.step = 104
            return
        }
        case 104: {
            if (toolsets.toast.indexOf("Backend set to firecrawl") !== 0)
                return
            check(toolsets.toast === "Backend set to firecrawl — needs Nous Portal sign-in to activate",
                  "a Nous-gated provider surfaces the sign-in cue", toolsets.toast)
            check(toolsets.lastWriteBody === "{\"provider\":\"firecrawl\"}"
                  && toolsets.lastWriteCall === "PUT api/tools/toolsets/web/provider",
                  "the provider select PUTs exactly {provider}", toolsets.lastWriteCall)
            toolsets.selectProvider("duckduckgo")
            root.step = 105
            return
        }
        case 105: {
            if (toolsets.toast !== "Backend set to duckduckgo")
                return
            check(JSON.parse(toolsets.providerRows[2]).is_active === true,
                  "a plain select activates the row", toolsets.providerRows[2])
            toolsets.runPostSetup("ddgs")
            root.step = 106
            return
        }
        case 106: {
            // Spawn, then the 1.2 s status poll until the action is terminal.
            var ddg = JSON.parse(toolsets.providerRows[2])
            if (ddg.runner_done_text === "" || ddg.runner_running)
                return
            check(toolsets.lastWriteCall === "POST api/tools/toolsets/web/post-setup"
                  && toolsets.lastWriteBody === "{\"key\":\"ddgs\"}",
                  "post-setup POSTs the exact path and {key}", toolsets.lastWriteCall)
            check(ddg.runner_done_text === "Setup finished (exit 0)",
                  "the runner shows the exit line when the poll is terminal", ddg.runner_done_text)
            check(ddg.installed === true,
                  "the terminal reload refreshes the readiness cue", ddg.status_text)
            toolsets.closeDetail()
            root.step = 107
            return
        }
        case 107: {
            if (toolsets.detailName !== "" || toolsets.listRows.length !== 3)
                return
            check(toolsets.detailName === "" && toolsets.listRows.length === 3,
                  "back on the list the three toolsets render again", toolsets.listRows.length)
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
            // Card E3.6: the model section, switched through the registry.
            settings.setActiveSection("model")
            return
        }
        case 26: {
            // The Loader instantiates model.qml on the switch; its own
            // Component.onCompleted runs activate + refresh against the fixture.
            if (modelSettings.loading || modelSettings.refreshSeq < 1)
                return
            check(settings.activeSection === "model", "the model section is selected",
                  settings.activeSection)
            check(modelSettings.mainLine === "anthropic · claude-sonnet-5",
                  "the main model row renders from the fixture", modelSettings.mainLine)
            check(modelSettings.auxSummary === "1 override · 5 auto",
                  "the aux summary counts the overrides", modelSettings.auxSummary)
            check(modelSettings.providerSlugs.length === 2 && modelSettings.pickerRowModels.length === 3,
                  "the catalog lists every fixture model",
                  modelSettings.pickerRowModels.length + " rows")
            check(modelSettings.lastWriteCall === "",
                  "loading the model section issues no write", modelSettings.lastWriteCall)
            modelSettings.openPicker("aux:vision")
            modelSettings.pick("openai", "gpt-5")
            root.step = 27
            return
        }
        case 27: {
            if (modelSettings.busy || modelSettings.lastWriteCall === "")
                return
            check(modelSettings.lastWriteCall === "POST api/model/set",
                  "an aux pick POSTs api/model/set", modelSettings.lastWriteCall)
            check(modelSettings.toast === "Aux task 'vision' set to openai / gpt-5",
                  "the aux toast confirms", modelSettings.toast)
            check(modelSettings.pickerTargetKey === "profile",
                  "the picker returns to the worker profile target", modelSettings.pickerTargetKey)
            modelSettings.openPicker("main")
            modelSettings.pick("anthropic", "claude-opus-5")
            root.step = 28
            return
        }
        case 28: {
            if (!modelSettings.confirmRequired)
                return
            check(modelSettings.confirmMessage.indexOf("expensive") !== -1,
                  "the expensive main model asks before it is set", modelSettings.confirmMessage)
            check(modelSettings.mainLine === "anthropic · claude-sonnet-5",
                  "the main model is unchanged until confirmed", modelSettings.mainLine)
            modelSettings.confirmExpensive()
            root.step = 29
            return
        }
        case 29: {
            if (modelSettings.confirmRequired || modelSettings.busy
                    || modelSettings.toast.indexOf("Main model set") !== 0)
                return
            check(modelSettings.toast === "Main model set to anthropic / claude-opus-5",
                  "the confirmed main model is set", modelSettings.toast)
            modelSettings.openPicker("profile")
            modelSettings.pick("openai", "gpt-5")
            root.step = 30
            return
        }
        case 30: {
            if (modelSettings.lastWriteCall !== "PUT api/profiles/default/model")
                return
            check(modelSettings.toast === "Successfully set profile model to gpt-5",
                  "the worker profile model write confirms", modelSettings.toast)
            // A refused MoA number stays inline and never reaches the wire.
            modelSettings.moaSetField("reference_timeout", "soon")
            root.step = 31
            return
        }
        case 31: {
            if (modelSettings.error === "")
                return
            check(modelSettings.error.indexOf("not a number") !== -1,
                  "a bad MoA number surfaces inline", modelSettings.error)
            check(modelSettings.lastWriteCall === "PUT api/profiles/default/model",
                  "a draft edit never writes", modelSettings.lastWriteCall)
            root.step = 32
            settings.setActiveSection("keys")
            return
        }
        case 32: {
            // Keys section: wait for the page to load its fixture list, then
            // check the registry switch and the rendered list through the
            // REAL page + bridge.
            if (settings.activeSection !== "keys" || envKeys.refreshSeq < 1 || envKeys.rowKeys.length === 0)
                return
            check(settings.sectionPage.indexOf("qml/settings/keys.qml") !== -1,
                  "the keys section resolves through the registry",
                  settings.sectionPage)
            check(envKeys.categories.join(",") === "LLM Providers,Tool API Keys,Messaging Platforms,Agent Settings,Other",
                  "keys categories: known order then Other",
                  envKeys.categories.join(","))
            check(envKeys.totalCount === 6 && envKeys.rowKeys[0] === "ANTHROPIC_API_KEY"
                  && envKeys.rowHeaders[0] === "LLM Providers (2)",
                  "keys rows: grouped under counted headers",
                  envKeys.rowKeys.join(","))
            check(envKeys.rowValues[0] === "Not configured" && envKeys.rowStatus[0] === "Not Set",
                  "an unset key shows the Not configured cue", envKeys.rowValues[0])
            check(envKeys.rowRevealed.join(",").indexOf("true") === -1,
                  "keys start masked (no row revealed)", envKeys.rowRevealed.join(","))
            envKeys.reveal("OPENROUTER_API_KEY")
            root.step = 33
            return
        }
        case 33: {
            if (envKeys.lastCall !== "POST api/env/reveal")
                return
            check(envKeys.lastCall === "POST api/env/reveal",
                  "reveal POSTs the exact api/env/reveal path", envKeys.lastCall)
            check(envKeys.rowRevealed[1] === "true"
                  && envKeys.rowValues[1] === "fixture-value-OPENROUTER_API_KEY",
                  "reveal shows the live value in its row", envKeys.rowValues[1])
            envKeys.requestDelete("FIRECRAWL_API_KEY")
            root.step = 34
            return
        }
        case 34: {
            if (envKeys.deleteTarget !== "FIRECRAWL_API_KEY")
                return
            check(envKeys.lastCall === "POST api/env/reveal",
                  "opening the delete confirm sends no DELETE", envKeys.lastCall)
            envKeys.dismissDelete()
            root.step = 35
            return
        }
        case 35: {
            if (envKeys.deleteTarget !== "")
                return
            check(envKeys.lastCall === "POST api/env/reveal",
                  "cancelling the delete confirm sends no DELETE", envKeys.lastCall)
            envKeys.requestDelete("FIRECRAWL_API_KEY")
            root.step = 36
            return
        }
        case 36: {
            if (envKeys.deleteTarget !== "FIRECRAWL_API_KEY")
                return
            envKeys.confirmDelete()
            root.step = 37
            return
        }
        case 37: {
            if (envKeys.totalCount !== 5 || envKeys.loading)
                return
            check(envKeys.lastCall === "DELETE api/env" && envKeys.keysChanged,
                  "confirmed delete DELETEs api/env and raises the restart prompt",
                  envKeys.lastCall)
            check(envKeys.toast === "Key deleted successfully",
                  "the delete toast confirms", envKeys.toast)
            settings.setActiveSection("config")
            root.step = 38
            return
        }
        case 38: {
            if (settings.activeSection !== "config")
                return
            check(settings.sectionPage.indexOf("qml/settings/config.qml") !== -1,
                  "switching back resolves the config page", settings.sectionPage)
            root.step = 39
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
            root.failures++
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
