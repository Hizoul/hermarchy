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

import click.mmb2.hermarchy 1.0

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

    ModelSettings {
        id: modelSettings
    }

    Providers {
        id: providers
    }

    Toolsets {
        id: toolsets
    }

    Mcp {
        id: mcp
    }

    // Card E3.5 keys bridge (the page's `envKeys` resolves to this one).
    EnvKeys {
        id: envKeys
    }

    // Card E3.9 skills bridge (the page's `skills` resolves to this one).
    Skills {
        id: skills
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
        modelSettings.startModelFixture()
        providers.startProvidersFixture()
        toolsets.startToolsetsFixture()
        envKeys.startKeysFixture()
        skills.startSkillsFixture()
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
            modelSettings.pumpModelSettings()
            providers.pumpProviders()
            toolsets.pumpToolsets()
            envKeys.pumpKeys()
            skills.pumpSkills()
            mcp.pumpMcp()
            root.advance()
        }
    }

    function advance() {
        switch (root.step) {
        case -1: {
            // The shell registry: config first, skills between
            // toolsets and providers (the locked order).
            check(settings.sectionIds[0] === "config"
                   && settings.sectionIds.indexOf("skills") > settings.sectionIds.indexOf("toolsets")
                   && settings.sectionIds.indexOf("plugins") > settings.sectionIds.indexOf("skills")
                   && settings.sectionIds.indexOf("mcp") > settings.sectionIds.indexOf("plugins")
                   && settings.sectionIds.indexOf("providers") > settings.sectionIds.indexOf("mcp")
                   && settings.sectionIds.indexOf("keys") > settings.sectionIds.indexOf("providers")
                   && settings.sectionIds[settings.sectionIds.length - 2] === "desktop"
                   && settings.sectionIds[settings.sectionIds.length - 1] === "kanban",
                  "section registry: config first, skills between toolsets and providers, keys before the Q8 desktop row, kanban last (t_dbe4f8c9)",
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
            settings.setActiveSection("keys")
            return
        }
        case 26: {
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
            root.step = 27
            return
        }
        case 27: {
            if (envKeys.lastCall !== "POST api/env/reveal")
                return
            check(envKeys.lastCall === "POST api/env/reveal",
                  "reveal POSTs the exact api/env/reveal path", envKeys.lastCall)
            check(envKeys.rowRevealed[1] === "true"
                  && envKeys.rowValues[1] === "fixture-value-OPENROUTER_API_KEY",
                  "reveal shows the live value in its row", envKeys.rowValues[1])
            envKeys.requestDelete("FIRECRAWL_API_KEY")
            root.step = 28
            return
        }
        case 28: {
            if (envKeys.deleteTarget !== "FIRECRAWL_API_KEY")
                return
            check(envKeys.lastCall === "POST api/env/reveal",
                  "opening the delete confirm sends no DELETE", envKeys.lastCall)
            envKeys.dismissDelete()
            root.step = 29
            return
        }
        case 29: {
            if (envKeys.deleteTarget !== "")
                return
            check(envKeys.lastCall === "POST api/env/reveal",
                  "cancelling the delete confirm sends no DELETE", envKeys.lastCall)
            envKeys.requestDelete("FIRECRAWL_API_KEY")
            root.step = 30
            return
        }
        case 30: {
            if (envKeys.deleteTarget !== "FIRECRAWL_API_KEY")
                return
            envKeys.confirmDelete()
            root.step = 31
            return
        }
        case 31: {
            if (envKeys.totalCount !== 5 || envKeys.loading)
                return
            check(envKeys.lastCall === "DELETE api/env" && envKeys.keysChanged,
                  "confirmed delete DELETEs api/env and raises the restart prompt",
                  envKeys.lastCall)
            check(envKeys.toast === "Key deleted successfully",
                  "the delete toast confirms", envKeys.toast)
            settings.setActiveSection("config")
            root.step = 32
            return
        }
        case 32: {
            if (settings.activeSection !== "config")
                return
            check(settings.sectionPage.indexOf("qml/settings/config.qml") !== -1,
                  "switching back resolves the config page", settings.sectionPage)
            root.step = 33
            return
        }
        // ── skills section (E3.9): the registry row, the real page, then
        // every flow against the canned skills fixture. Each leg waits on
        // the bridge's own snapshot (no timing guesses).
        case 33: {
            settings.setActiveSection("skills")
            check(settings.activeSection === "skills",
                  "the skills row selects through the registry", settings.activeSection)
            check(settings.sectionPage.indexOf("qml/settings/skills.qml") !== -1,
                  "the skills page resolves through the registry", settings.sectionPage)
            root.step = 34
            return
        }
        case 34: {
            // The page instantiated; its activate + refresh ran on the fixture.
            if (skills.refreshSeq < 1 || skills.skillNames.length === 0)
                return
            check(skills.skillNames.join(",") === "nowcast,kanban-triage,weather-alerts",
                  "installed skills render in wire order", skills.skillNames.join(","))
            check(skills.totalInstalled === 3, "the total counts every installed skill",
                  String(skills.totalInstalled))
            check(skills.categories.join(",") === "All,productivity,weather",
                  "category chips: All first, then sorted", skills.categories.join(","))
            check(skills.sources.join(",") === "built-in,hub,optional",
                  "source chips are distinct and sorted", skills.sources.join(","))
            check(skills.skillSourceLabels[1] === "hub" && skills.skillSourceTones[1] === "accent",
                  "the hub source cue maps to the accent tone",
                  skills.skillSourceLabels[1] + "/" + skills.skillSourceTones[1])
            check(skills.skillUninstallable.join(",") === "false,true,false",
                  "uninstall is offered only for hub skills", skills.skillUninstallable.join(","))
            skills.setStatusFilter("disabled")
            root.step = 35
            return
        }
        case 35: {
            if (skills.skillNames.length !== 1)
                return
            check(skills.skillNames[0] === "kanban-triage",
                  "the disabled status keeps only kanban-triage", skills.skillNames.join(","))
            skills.setStatusFilter("all")
            skills.setSearchQuery("rain")
            root.step = 36
            return
        }
        case 36: {
            if (skills.skillNames.length !== 1)
                return
            check(skills.skillNames[0] === "nowcast",
                  "the search matches a description (\"rain\")", skills.skillNames.join(","))
            skills.setSearchQuery("")
            root.step = 37
            return
        }
        case 37: {
            if (skills.skillNames.length !== 3)
                return
            skills.setCategoryFilter("weather")
            root.step = 38
            return
        }
        case 38: {
            if (skills.skillNames.length !== 2)
                return
            check(skills.skillNames.join(",") === "nowcast,weather-alerts",
                  "the weather category keeps its two skills", skills.skillNames.join(","))
            skills.setCategoryFilter("All")
            root.step = 39
            return
        }
        case 39: {
            if (skills.skillNames.length !== 3)
                return
            skills.toggle("kanban-triage", true)
            root.step = 40
            return
        }
        case 40: {
            // The toggle PUTs {name, enabled}; the re-list shows the new state.
            const idx = skills.skillNames.indexOf("kanban-triage")
            if (idx < 0 || skills.skillEnabled[idx] !== "true" || skills.toggling !== "")
                return
            check(skills.lastWriteCall === "PUT api/skills/toggle",
                  "toggle PUTs the exact toggle path", skills.lastWriteCall)
            check(skills.lastWriteBody === "{\"name\":\"kanban-triage\",\"enabled\":true}",
                  "toggle body is exactly {name, enabled}", skills.lastWriteBody)
            skills.openEditor("nowcast")
            root.step = 41
            return
        }
        case 41: {
            // The editor reads the content first (read → edit → save).
            if (!skills.editorOpen || skills.editorLoading || skills.editorText === "")
                return
            check(skills.editorName === "nowcast" && skills.editorText.indexOf("# nowcast") === 0,
                  "the content editor loads the skill body", skills.editorText)
            check(!skills.editorDirty, "a freshly loaded editor is clean", String(skills.editorDirty))
            skills.editorSetText("# saved by smoke")
            root.step = 42
            return
        }
        case 42: {
            if (!skills.editorDirty)
                return
            check(skills.editorDirty, "an edit makes the editor dirty")
            skills.closeEditor() // cancel: the draft is discarded
            root.step = 43
            return
        }
        case 43: {
            if (skills.editorOpen)
                return
            check(!skills.editorOpen, "cancel closes the editor")
            skills.openEditor("nowcast")
            root.step = 44
            return
        }
        case 44: {
            if (!skills.editorOpen || skills.editorLoading || skills.editorText === "")
                return
            check(skills.editorText.indexOf("# nowcast") === 0,
                  "cancel discarded the draft: a reopen shows the saved body", skills.editorText)
            skills.editorSetText("# saved by smoke")
            skills.saveEditor()
            root.step = 45
            return
        }
        case 45: {
            if (skills.editorSaving || skills.lastWriteCall !== "PUT api/skills/content")
                return
            check(skills.lastWriteBody === "{\"name\":\"nowcast\",\"content\":\"# saved by smoke\"}",
                  "save PUTs exactly {name, content}", skills.lastWriteBody)
            check(!skills.editorDirty, "a successful save clears the dirty flag")
            check(skills.toast === "Skill saved successfully", "the save toast confirms", skills.toast)
            skills.closeEditor()
            root.step = 46
            return
        }
        case 46: {
            if (skills.editorOpen)
                return
            // Uninstall gate 1: a built-in skill is refused before any write.
            skills.requestUninstall("nowcast")
            root.step = 47
            return
        }
        case 47: {
            if (skills.toast.indexOf("not a hub skill") === -1)
                return
            check(skills.uninstallPending === "", "a non-hub skill never arms the confirm")
            skills.requestUninstall("kanban-triage")
            root.step = 48
            return
        }
        case 48: {
            if (skills.uninstallPending !== "kanban-triage")
                return
            check(skills.lastWriteCall === "PUT api/skills/content",
                  "arming the uninstall confirm writes nothing", skills.lastWriteCall)
            skills.cancelUninstall()
            root.step = 49
            return
        }
        case 49: {
            if (skills.uninstallPending !== "")
                return
            check(skills.skillNames.indexOf("kanban-triage") !== -1,
                  "cancelling the confirm keeps the skill installed")
            skills.requestUninstall("kanban-triage")
            root.step = 50
            return
        }
        case 50: {
            if (skills.uninstallPending !== "kanban-triage")
                return
            skills.confirmUninstall()
            root.step = 51
            return
        }
        case 51: {
            if (skills.skillNames.indexOf("kanban-triage") !== -1 || skills.uninstalling !== "")
                return
            check(skills.lastWriteCall === "POST api/skills/hub/uninstall",
                  "confirmed uninstall POSTs the uninstall path", skills.lastWriteCall)
            check(skills.lastWriteBody === "{\"name\":\"kanban-triage\"}",
                  "uninstall body is exactly {name}", skills.lastWriteBody)
            check(skills.totalInstalled === 2 && skills.toast === "Uninstalled: kanban-triage",
                  "the re-list drops the skill and the toast confirms", skills.toast)
            skills.setView("hub")
            root.step = 52
            return
        }
        case 52: {
            // The hub landing: sources + featured (loaded on the view switch).
            if (skills.hubSourceLabels.length !== 2 || skills.hubFeaturedNames.length !== 1)
                return
            check(skills.hubSourceLabels[0] === "Hermes Hub" && skills.hubSourceTones[0] === "accent",
                  "the hub source chip renders with its label and accent tone",
                  skills.hubSourceLabels[0])
            check(skills.hubSourceLabels[1] === "MCP index · rate limited"
                  && skills.hubSourceTones[1] === "warning",
                  "a rate-limited source chip carries the suffix and warning tone",
                  skills.hubSourceLabels[1])
            check(skills.hubFeaturedNames[0] === "kanban", "featured skills render",
                  skills.hubFeaturedNames.join(","))
            check(skills.hubLanding, "the landing shows before any search")
            skills.hubSearch("weather")
            root.step = 53
            return
        }
        case 53: {
            if (skills.hubNames.length !== 2 || skills.hubSearching)
                return
            check(skills.hubNames.join(",") === "weather-radar,nowcast",
                  "hub search results render in wire order", skills.hubNames.join(","))
            check(skills.hubInstalled.join(",") === "false,true",
                  "the installed map marks already-installed hub skills",
                  skills.hubInstalled.join(","))
            check(skills.hubSourceCues[0] === "hub" && skills.hubSourceCueTones[0] === "accent",
                  "hub result cards carry the source-badge cue")
            check(skills.hubSourceCounts === "hub 2 · mcp 0", "the per-source counts line",
                  skills.hubSourceCounts)
            check(skills.hubTimedOut === "mcp", "timed-out sources are shown", skills.hubTimedOut)
            check(!skills.hubLanding, "a non-empty query leaves the landing")
            skills.install("org/hub/weather-radar")
            root.step = 54
            return
        }
        case 54: {
            if (skills.installing !== "" || skills.lastWriteCall !== "POST api/skills/hub/install"
                    || skills.skillNames.indexOf("weather-radar") === -1)
                return
            check(skills.lastWriteBody === "{\"identifier\":\"org/hub/weather-radar\"}",
                  "install body is exactly {identifier}", skills.lastWriteBody)
            check(skills.toast === "Installed: org/hub/weather-radar", "the install toast confirms",
                  skills.toast)
            check(skills.totalInstalled === 3, "the post-install re-list adds the skill",
                  String(skills.totalInstalled))
            check(skills.hubInstalled[0] === "true", "the hub card flips to installed")
            skills.preview("org/hub/weather-radar")
            root.step = 55
            return
        }
        case 55: {
            if (skills.previewIdentifier !== "org/hub/weather-radar" || skills.previewLoading
                    || skills.previewText === "")
                return
            check(skills.previewText.indexOf("# org/hub/weather-radar") === 0,
                  "the preview shows the full skill body", skills.previewText)
            skills.scan("org/hub/weather-radar")
            root.step = 56
            return
        }
        case 56: {
            if (!skills.scanPresent || skills.scanLoading)
                return
            check(skills.scanVerdict === "warn" && skills.scanVerdictTone === "warning",
                  "the scan verdict renders with its tone",
                  skills.scanVerdict + "/" + skills.scanVerdictTone)
            check(skills.scanPolicyLabel === "Needs confirmation" && skills.scanPolicyTone === "warning",
                  "the scan policy renders as its label", skills.scanPolicyLabel)
            check(skills.scanLines.indexOf("[medium] network — SKILL.md:12") !== -1,
                  "the finding renders as file:line", skills.scanLines.join(" | "))
            check(skills.lastWriteCall === "POST api/skills/hub/install",
                  "the scan is advisory: it writes nothing", skills.lastWriteCall)
            skills.clearPreview()
            skills.clearScan()
            root.step = 57
            return
        }
        case 57: {
            if (skills.previewIdentifier !== "" || skills.scanPresent)
                return
            skills.updateAll()
            root.step = 58
            return
        }
        case 58: {
            if (skills.updating || skills.lastWriteCall !== "POST api/skills/hub/update")
                return
            check(skills.lastWriteBody === "{}", "update sends the empty object", skills.lastWriteBody)
            check(skills.toast === "Skills updated", "the update toast confirms", skills.toast)
            skills.setView("installed")
            root.step = 59
            return
        }
        case 59: {
            if (skills.view !== "installed" || skills.skillNames.length !== 3)
                return
            check(skills.skillNames.join(",") === "nowcast,weather-alerts,weather-radar",
                  "the installed view re-lists after every action", skills.skillNames.join(","))
            root.step = 60
            // Card E3.6: the model section, switched through the registry.
            settings.setActiveSection("model")
            return
        }
        case 60: {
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
            root.step = 61
            return
        }
        case 61: {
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
            root.step = 62
            return
        }
        case 62: {
            if (!modelSettings.confirmRequired)
                return
            check(modelSettings.confirmMessage.indexOf("expensive") !== -1,
                  "the expensive main model asks before it is set", modelSettings.confirmMessage)
            check(modelSettings.mainLine === "anthropic · claude-sonnet-5",
                  "the main model is unchanged until confirmed", modelSettings.mainLine)
            modelSettings.confirmExpensive()
            root.step = 63
            return
        }
        case 63: {
            if (modelSettings.confirmRequired || modelSettings.busy
                    || modelSettings.toast.indexOf("Main model set") !== 0)
                return
            check(modelSettings.toast === "Main model set to anthropic / claude-opus-5",
                  "the confirmed main model is set", modelSettings.toast)
            modelSettings.openPicker("profile")
            modelSettings.pick("openai", "gpt-5")
            root.step = 64
            return
        }
        case 64: {
            if (modelSettings.lastWriteCall !== "PUT api/profiles/default/model")
                return
            check(modelSettings.toast === "Successfully set profile model to gpt-5",
                  "the worker profile model write confirms", modelSettings.toast)
            // A refused MoA number stays inline and never reaches the wire.
            modelSettings.moaSetField("reference_timeout", "soon")
            root.step = 65
            return
        }
        case 65: {
            if (modelSettings.error === "")
                return
            check(modelSettings.error.indexOf("not a number") !== -1,
                  "a bad MoA number surfaces inline", modelSettings.error)
            check(modelSettings.lastWriteCall === "PUT api/profiles/default/model",
                  "a draft edit never writes", modelSettings.lastWriteCall)
            root.step = 66
            return
        }
        case 66: {
            // Daybreak (#1773): the fixture lists it on claude-opus-5, so the
            // switch renders; the fixture has no gateway socket, so a write is
            // refused and the switch must snap back to the confirmed value.
            if (modelSettings.busy || !modelSettings.daybreakListed)
                return
            const toggle = pageLoader.item.sectionItem.daybreakToggle
            check(toggle !== null && toggle.checked === false && modelSettings.daybreakEnabled === false,
                  "Daybreak is listed and starts off", String(toggle && toggle.checked))
            toggle.click()
            root.step = 67
            return
        }
        case 67: {
            if (modelSettings.busy || modelSettings.error.indexOf("Daybreak") === -1)
                return
            const toggle = pageLoader.item.sectionItem.daybreakToggle
            check(modelSettings.error === "Daybreak needs a live gateway connection.",
                  "a refused Daybreak write says why", modelSettings.error)
            check(modelSettings.daybreakEnabled === false && toggle.checked === false,
                  "a refused Daybreak write snaps the switch back to the confirmed value",
                  String(toggle.checked))
            root.step = 68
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
            root.failures++  // a timeout is a failed check, never a silent pass
            root.report.push("FAIL watchdog timeout — the settings smoke never finished (step " + root.step
                             + ", daybreakListed=" + modelSettings.daybreakListed
                             + ", busy=" + modelSettings.busy
                             + ", error=" + modelSettings.error + ")")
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
