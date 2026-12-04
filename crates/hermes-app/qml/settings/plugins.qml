// Card E3.10 plugins section: installed plugins (enable/disable, visibility,
// rescan, update + consent, uninstall + confirm), the catalog sub-view
// (search, tier filter, install/update), the URL install, the providers
// editor and the plugin settings detail (typed fields + secret → env).
// Port of mobile PluginsScreen.kt / CatalogPluginsView.kt /
// PluginDetailDialog.kt semantics — NOT their Compose shapes. ALL state lives
// in the Plugins bridge (`plugins_bridge.rs`); this file only binds the JSON
// snapshots and forwards commands (AGENTS.md: QML is dumb). Theme tokens only.
//
// Desktop deltas (protocol-notes §"Plugins section (E3.10)"): the install
// sheet is an inline card; enable/disable has no confirm (mobile parity);
// the memory-provider "Manage" link is out of scope.
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

import click.mmb2.hermarchy 1.0

Item {
    id: root

    Component.onCompleted: {
        root.syncFromBridge()
        plugins.activate("")
        plugins.refresh()
    }

    // ── parsed snapshots (the bridge publishes JSON text) ──
    function parseList(text) {
        if (!text) return []
        try { return JSON.parse(text) } catch (e) { return [] }
    }
    function parseObj(text) {
        if (!text) return null
        try { return JSON.parse(text) } catch (e) { return null }
    }

    // Cached snapshot views. A list is re-assigned ONLY when its JSON text
    // changed: every snapshot re-notifies, and a fresh array per snapshot
    // would rebuild the Repeaters and drop keyboard focus mid-tab.
    property var plugList: []
    property var orphanList: []
    property var catList: []
    property var providers: ({})
    property var consent: null
    property var detail: null
    property var detailFields: []
    property var _cache: ({})

    function cached(key, text) {
        if (_cache[key] === text) return false
        _cache[key] = text
        return true
    }

    function syncFromBridge() {
        if (cached("plug", plugins.pluginsJson)) plugList = parseList(plugins.pluginsJson)
        if (cached("orphan", plugins.orphansJson)) orphanList = parseList(plugins.orphansJson)
        if (cached("cat", plugins.catalogJson)) catList = parseList(plugins.catalogJson)
        if (cached("prov", plugins.providersJson)) providers = parseObj(plugins.providersJson) || ({})
        if (cached("consent", plugins.consentJson)) consent = parseObj(plugins.consentJson)
        if (cached("detail", plugins.detailJson)) {
            detail = parseObj(plugins.detailJson)
            // Settings fields re-model only when the plugin or the field set changes.
            const sig = detail ? detail.name + "|" + detail.fields.map(f => f.key).join(",") : ""
            if (sig !== _cache.detailSig) {
                _cache.detailSig = sig
                detailFields = detail ? detail.fields : []
            }
        }
    }

    Connections {
        target: plugins
        function onPluginsChanged() { root.syncFromBridge() }
    }

    function editOf(key) {
        if (!detail) return ""
        for (let i = 0; i < detail.fields.length; i++)
            if (detail.fields[i].key === key) return detail.fields[i].edit
        return ""
    }

    function choiceLabel(name) {
        return name === "" ? qsTr("(config defaults)") : name
    }

    function tierLabel(tier) {
        return tier === "" ? qsTr("Unrated") : tier
    }

    // URL install inputs (cleared by the bridge's install-done sequence).
    property string installUrl: ""
    property bool installForce: false
    property bool installEnable: true
    property int lastInstallSeq: 0
    Connections {
        target: plugins
        function onPluginsChanged() {
            if (plugins.installDoneSeq !== root.lastInstallSeq) {
                root.lastInstallSeq = plugins.installDoneSeq
                root.installUrl = ""
            }
        }
    }

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: Theme.spaceMd
        spacing: Theme.spaceSm

        // ── header: title + rescan ──
        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.spaceSm

            Label {
                text: qsTr("Plugins")
                font.bold: true
                font.pixelSize: Theme.fontHeading
                color: Theme.colorText
            }

            Item { Layout.fillWidth: true }

            // Card #1783: the profile's auto-update switch (backend-owned).
            Label {
                text: qsTr("Auto-update")
                color: Theme.colorTextDim
                font.pixelSize: Theme.fontSmall
            }

            HSwitch {
                checked: plugins.autoApply
                enabled: !plugins.autoUpdateBusy
                activeFocusOnTab: true
                onToggled: plugins.setAutoUpdate(checked)
            }

            HButton {
                text: plugins.updateAllBusy ? qsTr("Updating…") : qsTr("Update all")
                enabled: !plugins.updateAllBusy && !plugins.rescanBusy
                activeFocusOnTab: true
                onClicked: plugins.updateAll()
            }

            HButton {
                text: plugins.rescanBusy ? qsTr("Rescanning…") : qsTr("Rescan")
                enabled: !plugins.rescanBusy
                activeFocusOnTab: true
                onClicked: plugins.rescan()
            }
        }

        // ── sub-view switch: installed | catalog ──
        RowLayout {
            spacing: Theme.spaceXs

            HButton {
                text: qsTr("Installed")
                highlighted: plugins.tab === "installed"
                activeFocusOnTab: true
                onClicked: plugins.setTab("installed")
            }
            HButton {
                text: qsTr("Catalog")
                highlighted: plugins.tab === "catalog"
                activeFocusOnTab: true
                onClicked: plugins.setTab("catalog")
            }
        }

        Label {
            Layout.fillWidth: true
            visible: plugins.toast !== ""
            text: plugins.toast
            color: Theme.colorAccent
            wrapMode: Text.Wrap
        }

        Label {
            Layout.fillWidth: true
            visible: plugins.error !== "" && plugins.tab === "installed"
            text: plugins.error
            color: Theme.colorError
            wrapMode: Text.Wrap
        }

        StackLayout {
            Layout.fillWidth: true
            Layout.fillHeight: true
            currentIndex: plugins.tab === "catalog" ? 1 : 0

            // ════════ installed ════════
            HScrollView {
                id: smoothScroll3
                SmoothWheelHandler { flickable: smoothScroll3.contentItem }
                Layout.fillWidth: true
                Layout.fillHeight: true
                contentWidth: availableWidth
                clip: true

                ColumnLayout {
                    width: parent.width
                    spacing: Theme.spaceSm

                    // ── URL install (inline; mobile uses a sheet) ──
                    Rectangle {
                        Layout.fillWidth: true
                        implicitHeight: installCol.implicitHeight + 2 * Theme.spaceMd
                        color: Theme.colorSurface
                        radius: Theme.radiusSm
                        border.color: Theme.colorBorder

                        ColumnLayout {
                            id: installCol
                            anchors.fill: parent
                            anchors.margins: Theme.spaceMd
                            spacing: Theme.spaceXs

                            Label {
                                text: qsTr("Install a plugin")
                                font.bold: true
                                color: Theme.colorText
                            }
                            Label {
                                Layout.fillWidth: true
                                text: qsTr("Repository URL or identifier")
                                color: Theme.colorTextDim
                                font.pixelSize: Theme.fontSmall
                                wrapMode: Text.Wrap
                            }
                            HTextField {
                                id: installField
                                Layout.fillWidth: true
                                placeholderText: qsTr("owner/repo or https://…")
                                text: root.installUrl
                                enabled: !plugins.installBusy
                                activeFocusOnTab: true
                                onTextEdited: root.installUrl = text
                            }
                            RowLayout {
                                spacing: Theme.spaceMd

                                HCheckBox {
                                    text: qsTr("Force reinstall")
                                    checked: root.installForce
                                    enabled: !plugins.installBusy
                                    activeFocusOnTab: true
                                    onToggled: root.installForce = checked
                                }
                                HCheckBox {
                                    text: qsTr("Enable after install")
                                    checked: root.installEnable
                                    enabled: !plugins.installBusy
                                    activeFocusOnTab: true
                                    onToggled: root.installEnable = checked
                                }
                                Item { Layout.fillWidth: true }
                                HButton {
                                    text: plugins.installBusy ? qsTr("Installing…") : qsTr("Install")
                                    enabled: !plugins.installBusy && root.installUrl.trim() !== ""
                                    activeFocusOnTab: true
                                    onClicked: plugins.installIdentifier(root.installUrl, root.installForce, root.installEnable)
                                }
                            }
                        }
                    }

                    // ── providers editor ──
                    Rectangle {
                        Layout.fillWidth: true
                        visible: (root.providers.memory_choices || []).length > 1
                                 || (root.providers.context_choices || []).length > 1
                        implicitHeight: provCol.implicitHeight + 2 * Theme.spaceMd
                        color: Theme.colorSurface
                        radius: Theme.radiusSm
                        border.color: Theme.colorBorder

                        ColumnLayout {
                            id: provCol
                            anchors.fill: parent
                            anchors.margins: Theme.spaceMd
                            spacing: Theme.spaceXs

                            Label {
                                text: qsTr("Providers")
                                font.bold: true
                                color: Theme.colorText
                            }
                            Label {
                                Layout.fillWidth: true
                                text: qsTr("Choose the memory provider and the context engine, then save.")
                                color: Theme.colorTextDim
                                font.pixelSize: Theme.fontSmall
                                wrapMode: Text.Wrap
                            }
                            Label {
                                text: qsTr("Memory provider")
                                color: Theme.colorTextDim
                                font.pixelSize: Theme.fontSmall
                            }
                            HComboBox {
                                id: memoryBox
                                Layout.fillWidth: true
                                activeFocusOnTab: true
                                model: (root.providers.memory_choices || []).map(root.choiceLabel)
                                currentIndex: (root.providers.memory_choices || []).indexOf(root.providers.memory_provider || "")
                                onActivated: plugins.setMemoryProvider(root.providers.memory_choices[index])
                            }
                            Label {
                                text: qsTr("Context engine")
                                color: Theme.colorTextDim
                                font.pixelSize: Theme.fontSmall
                            }
                            HComboBox {
                                id: contextBox
                                Layout.fillWidth: true
                                activeFocusOnTab: true
                                model: root.providers.context_choices || []
                                currentIndex: (root.providers.context_choices || []).indexOf(root.providers.context_engine || "")
                                onActivated: plugins.setContextEngine(root.providers.context_choices[index])
                            }
                            HButton {
                                text: plugins.providersBusy ? qsTr("Saving…") : qsTr("Save")
                                enabled: !plugins.providersBusy
                                activeFocusOnTab: true
                                onClicked: plugins.saveProviders()
                            }
                        }
                    }

                    // ── plugin cards ──
                    Label {
                        Layout.fillWidth: true
                        visible: root.plugList.length === 0 && !root.orphanList.length
                        text: plugins.loading ? qsTr("Loading plugins…")
                                              : qsTr("No plugins installed. Install one above or browse the catalog.")
                        color: Theme.colorTextDim
                        wrapMode: Text.Wrap
                    }

                    Repeater {
                        model: root.plugList

                        delegate: Rectangle {
                            id: card
                            required property var modelData
                            readonly property bool busy: plugins.busyRow === modelData.name

                            Layout.fillWidth: true
                            implicitHeight: cardCol.implicitHeight + 2 * Theme.spaceMd
                            color: Theme.colorSurface
                            radius: Theme.radiusSm
                            border.color: Theme.colorBorder

                            // whole-card click opens the settings detail
                            MouseArea {
                                anchors.fill: parent
                                onClicked: plugins.openDetail(card.modelData.name)
                            }

                            RowLayout {
                                anchors.fill: parent
                                anchors.margins: Theme.spaceMd
                                spacing: Theme.spaceMd

                                ColumnLayout {
                                    id: cardCol
                                    Layout.fillWidth: true
                                    spacing: Theme.spaceXs

                                    RowLayout {
                                        spacing: Theme.spaceSm
                                        Label {
                                            text: card.modelData.name
                                            font.bold: true
                                            color: Theme.colorText
                                        }
                                        Label {
                                            text: card.modelData.status || qsTr("inactive")
                                            color: card.modelData.enabled ? Theme.colorOnSuccess : Theme.colorTextDim
                                            font.pixelSize: Theme.fontSmall
                                        }
                                        Label {
                                            visible: card.modelData.auth_required
                                            text: qsTr("Auth Required")
                                            color: Theme.colorError
                                            font.pixelSize: Theme.fontSmall
                                        }
                                    }
                                    Label {
                                        Layout.fillWidth: true
                                        text: [card.modelData.version ? "v" + card.modelData.version : "",
                                               card.modelData.source].filter(s => s !== "").join(" • ")
                                        color: Theme.colorTextDim
                                        font.pixelSize: Theme.fontSmall
                                    }
                                    Label {
                                        Layout.fillWidth: true
                                        text: card.modelData.description || qsTr("No description")
                                        color: Theme.colorText
                                        wrapMode: Text.Wrap
                                    }
                                    Label {
                                        Layout.fillWidth: true
                                        visible: (card.modelData.slots || []).length > 0
                                        text: qsTr("Dashboard slots: %1").arg((card.modelData.slots || []).join(", "))
                                        color: Theme.colorTextDim
                                        font.pixelSize: Theme.fontSmall
                                        wrapMode: Text.Wrap
                                    }
                                    Label {
                                        Layout.fillWidth: true
                                        visible: card.modelData.auth_required && card.modelData.auth_command !== ""
                                        text: qsTr("Run: %1").arg(card.modelData.auth_command)
                                        color: Theme.colorTextDim
                                        font.pixelSize: Theme.fontSmall
                                        wrapMode: Text.Wrap
                                    }
                                }

                                ColumnLayout {
                                    spacing: Theme.spaceXs

                                    HSwitch {
                                        visible: card.modelData.installed
                                        checked: card.modelData.enabled
                                        enabled: !card.busy
                                        activeFocusOnTab: true
                                        onToggled: plugins.toggle(card.modelData.name, checked)
                                    }
                                    HButton {
                                        visible: card.modelData.installed && card.modelData.has_dashboard_manifest
                                        text: card.modelData.user_hidden ? qsTr("Show in sidebar")
                                                                         : qsTr("Hide from sidebar")
                                        enabled: !card.busy
                                        activeFocusOnTab: true
                                        onClicked: plugins.setVisibility(card.modelData.name)
                                    }
                                    HButton {
                                        visible: card.modelData.installed && card.modelData.can_update_git
                                        text: qsTr("Update")
                                        enabled: !card.busy
                                        activeFocusOnTab: true
                                        onClicked: plugins.update(card.modelData.name)
                                    }
                                    HButton {
                                        visible: card.modelData.removable
                                        text: qsTr("Uninstall")
                                        enabled: !card.busy
                                        activeFocusOnTab: true
                                        onClicked: plugins.requestRemove(card.modelData.name)
                                    }
                                    HButton {
                                        visible: !card.modelData.installed
                                        text: qsTr("Enable")
                                        enabled: !card.busy
                                        activeFocusOnTab: true
                                        onClicked: plugins.toggle(card.modelData.name, true)
                                    }
                                }
                            }
                        }
                    }

                    // ── orphan dashboard plugins (read-only) ──
                    Label {
                        visible: root.orphanList.length > 0
                        text: qsTr("Dashboard-only plugins")
                        font.bold: true
                        color: Theme.colorTextDim
                    }
                    Repeater {
                        model: root.orphanList

                        delegate: Rectangle {
                            required property var modelData

                            Layout.fillWidth: true
                            implicitHeight: orphanCol.implicitHeight + 2 * Theme.spaceMd
                            color: Theme.colorSurface
                            radius: Theme.radiusSm
                            border.color: Theme.colorBorder

                            ColumnLayout {
                                id: orphanCol
                                anchors.fill: parent
                                anchors.margins: Theme.spaceMd
                                Label {
                                    text: modelData.name
                                    font.bold: true
                                    color: Theme.colorText
                                }
                                Label {
                                    Layout.fillWidth: true
                                    text: modelData.description
                                    color: Theme.colorTextDim
                                    wrapMode: Text.Wrap
                                }
                            }
                        }
                    }
                }
            }

            // ════════ catalog ════════
            ColumnLayout {
                Layout.fillWidth: true
                Layout.fillHeight: true
                spacing: Theme.spaceSm

                HTextField {
                    Layout.fillWidth: true
                    placeholderText: qsTr("Search plugins")
                    text: plugins.catalogQuery
                    activeFocusOnTab: true
                    onTextEdited: plugins.setCatalogQuery(text)
                }

                RowLayout {
                    spacing: Theme.spaceXs

                    Repeater {
                        model: [["", qsTr("All")], ["official", qsTr("Official")], ["community", qsTr("Community")]]

                        delegate: HButton {
                            required property var modelData
                            text: modelData[1]
                            highlighted: plugins.catalogTier === modelData[0]
                            activeFocusOnTab: true
                            onClicked: plugins.setCatalogTier(modelData[0])
                        }
                    }
                }

                Label {
                    Layout.fillWidth: true
                    visible: plugins.catalogError !== ""
                    text: plugins.catalogError
                    color: Theme.colorError
                    wrapMode: Text.Wrap
                }

                Label {
                    Layout.fillWidth: true
                    visible: plugins.catalogLoading
                    text: qsTr("Loading catalog…")
                    color: Theme.colorTextDim
                }

                HScrollView {
                    id: smoothScroll2
                    SmoothWheelHandler { flickable: smoothScroll2.contentItem }
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    contentWidth: availableWidth
                    clip: true

                    ColumnLayout {
                        width: parent.width
                        spacing: Theme.spaceSm

                        Label {
                            Layout.fillWidth: true
                            visible: !plugins.catalogLoading && root.catList.length === 0
                            text: qsTr("No catalog entries match.")
                            color: Theme.colorTextDim
                        }

                        Repeater {
                            model: root.catList

                            delegate: Rectangle {
                                id: entry
                                required property var modelData
                                readonly property bool installing: plugins.catalogInstalling === modelData.name

                                Layout.fillWidth: true
                                implicitHeight: entryRow.implicitHeight + 2 * Theme.spaceMd
                                color: Theme.colorSurface
                                radius: Theme.radiusSm
                                border.color: Theme.colorBorder

                                RowLayout {
                                    id: entryRow
                                    anchors.fill: parent
                                    anchors.margins: Theme.spaceMd
                                    spacing: Theme.spaceMd

                                    ColumnLayout {
                                        Layout.fillWidth: true
                                        spacing: Theme.spaceXs

                                        RowLayout {
                                            spacing: Theme.spaceSm
                                            Label {
                                                text: entry.modelData.display_name
                                                font.bold: true
                                                color: Theme.colorText
                                            }
                                            Label {
                                                text: entry.modelData.is_official ? qsTr("Official") : qsTr("Community")
                                                color: entry.modelData.is_official ? Theme.colorOnSuccess : Theme.colorTextDim
                                                font.pixelSize: Theme.fontSmall
                                            }
                                            Label {
                                                visible: entry.modelData.installed
                                                text: qsTr("Installed")
                                                color: Theme.colorOnSuccess
                                                font.pixelSize: Theme.fontSmall
                                            }
                                            Label {
                                                visible: entry.modelData.update_available
                                                text: qsTr("Update available")
                                                color: Theme.colorAccent
                                                font.pixelSize: Theme.fontSmall
                                            }
                                        }
                                        Label {
                                            visible: entry.modelData.maintainer !== ""
                                            text: qsTr("by %1").arg(entry.modelData.maintainer)
                                            color: Theme.colorTextDim
                                            font.pixelSize: Theme.fontSmall
                                        }
                                        Label {
                                            Layout.fillWidth: true
                                            text: entry.modelData.description
                                            color: Theme.colorText
                                            wrapMode: Text.Wrap
                                        }
                                        Label {
                                            Layout.fillWidth: true
                                            visible: entry.modelData.requires_env.length > 0
                                            text: qsTr("Requires: %1").arg(entry.modelData.requires_env.join(", "))
                                            color: Theme.colorTextDim
                                            font.pixelSize: Theme.fontSmall
                                            wrapMode: Text.Wrap
                                        }
                                    }

                                    HButton {
                                        visible: entry.modelData.installed && entry.modelData.update_available
                                        text: qsTr("Update")
                                        enabled: plugins.catalogInstalling === ""
                                        activeFocusOnTab: true
                                        onClicked: plugins.installCatalog(entry.modelData.name, true)
                                    }
                                    HButton {
                                        visible: entry.modelData.installed && !entry.modelData.update_available
                                        text: qsTr("Installed")
                                        enabled: false
                                    }
                                    HButton {
                                        visible: !entry.modelData.installed
                                        text: entry.installing ? qsTr("Installing…") : qsTr("Install")
                                        enabled: plugins.catalogInstalling === ""
                                        activeFocusOnTab: true
                                        onClicked: plugins.installCatalog(entry.modelData.name, false)
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // ════════ dialogs ════════

    // Update consent (#1282): HTTP success alone is not an update.
    HDialog {
        id: consentDialog
        parent: Overlay.overlay
        anchors.centerIn: parent
        modal: true
        title: qsTr("Review new capabilities")
        visible: root.consent !== null
        closePolicy: Popup.NoAutoClose

        contentItem: Label {
            width: 420
            wrapMode: Text.Wrap
            color: Theme.colorText
            text: root.consent
                  ? (root.consent.lines.length > 0
                         ? qsTr("Updating %1 requires the additional capabilities below. Nothing has been installed yet. Accept these capabilities and update?").arg(root.consent.name)
                           + "\n\n" + root.consent.lines.join("\n")
                         : (root.consent.error !== "" ? root.consent.error
                                                       : qsTr("The update needs your approval, but no details were provided.")))
                  : ""
        }
        footer: RowLayout {
            Item { Layout.fillWidth: true }
            HButton {
                text: qsTr("Cancel")
                activeFocusOnTab: true
                onClicked: plugins.cancelUpdate()
            }
            HButton {
                text: qsTr("Accept & update")
                enabled: root.consent !== null && plugins.busyRow === ""
                activeFocusOnTab: true
                onClicked: plugins.confirmUpdate()
            }
        }
    }

    // Uninstall confirm (mobile requestRemovePlugin gate lives in the engine).
    HDialog {
        id: removeDialog
        parent: Overlay.overlay
        anchors.centerIn: parent
        modal: true
        title: qsTr("Uninstall plugin?")
        visible: plugins.removeConfirm !== ""
        closePolicy: Popup.NoAutoClose

        contentItem: Label {
            width: 380
            wrapMode: Text.Wrap
            color: Theme.colorText
            text: qsTr("This will remove the \"%1\" plugin from your agent.").arg(plugins.removeConfirm)
        }
        footer: RowLayout {
            Item { Layout.fillWidth: true }
            HButton {
                text: qsTr("Cancel")
                activeFocusOnTab: true
                onClicked: plugins.cancelRemove()
            }
            HButton {
                text: qsTr("Uninstall")
                activeFocusOnTab: true
                onClicked: plugins.confirmRemove()
            }
        }
    }

    // Settings detail: servers + typed settings form. Opens for any row
    // (mobile); the form appears only when the gateway row carries a schema.
    HDialog {
        id: detailDialog
        parent: Overlay.overlay
        anchors.centerIn: parent
        width: Math.min(root.width - 2 * Theme.spaceLg, 560)
        height: Math.min(root.height - 2 * Theme.spaceLg, 620)
        modal: true
        title: root.detail ? root.detail.name : ""
        visible: root.detail !== null
        closePolicy: Popup.NoAutoClose

        contentItem: HScrollView {
            id: smoothScroll1
            SmoothWheelHandler { flickable: smoothScroll1.contentItem }
            contentWidth: availableWidth
            clip: true

            ColumnLayout {
                width: parent.width
                spacing: Theme.spaceSm

                Label {
                    Layout.fillWidth: true
                    visible: root.detail && root.detail.loading
                    text: qsTr("Loading plugin settings…")
                    color: Theme.colorTextDim
                }

                Label {
                    Layout.fillWidth: true
                    visible: root.detail && root.detail.error !== ""
                    text: root.detail ? root.detail.error : ""
                    color: Theme.colorError
                    wrapMode: Text.Wrap
                }

                Repeater {
                    model: root.detail ? root.detail.servers : []

                    delegate: Label {
                        required property var modelData
                        Layout.fillWidth: true
                        text: modelData.name + " — " + modelData.state
                              + (modelData.sentence !== "" ? ": " + modelData.sentence : "")
                        color: Theme.colorTextDim
                        font.pixelSize: Theme.fontSmall
                        wrapMode: Text.Wrap
                    }
                }

                Label {
                    visible: root.detailFields.length > 0
                    text: qsTr("Settings")
                    font.bold: true
                    color: Theme.colorText
                }

                Repeater {
                    model: root.detailFields

                    delegate: ColumnLayout {
                        id: fieldRow
                        required property var modelData
                        Layout.fillWidth: true
                        spacing: Theme.spaceXs

                        RowLayout {
                            Layout.fillWidth: true
                            Label {
                                text: fieldRow.modelData.label + (fieldRow.modelData.required ? " *" : "")
                                color: Theme.colorText
                                font.bold: true
                            }
                            Item { Layout.fillWidth: true }
                            Label {
                                visible: fieldRow.modelData.is_secret
                                text: fieldRow.modelData.has_value ? qsTr("Set") : qsTr("Not set")
                                color: fieldRow.modelData.has_value ? Theme.colorOnSuccess : Theme.colorTextDim
                                font.pixelSize: Theme.fontSmall
                            }
                        }
                        Label {
                            Layout.fillWidth: true
                            visible: fieldRow.modelData.description !== ""
                            text: fieldRow.modelData.description
                            color: Theme.colorTextDim
                            font.pixelSize: Theme.fontSmall
                            wrapMode: Text.Wrap
                        }
                        Label {
                            Layout.fillWidth: true
                            visible: fieldRow.modelData.is_secret && fieldRow.modelData.env !== ""
                            text: qsTr("Stored in .env as %1 (leave blank to keep)").arg(fieldRow.modelData.env)
                            color: Theme.colorTextDim
                            font.pixelSize: Theme.fontSmall
                            wrapMode: Text.Wrap
                        }

                        // boolean → switch
                        HSwitch {
                            visible: fieldRow.modelData.type === "boolean"
                            checked: root.editOf(fieldRow.modelData.key) === "true"
                            activeFocusOnTab: true
                            onToggled: plugins.setDetailEdit(fieldRow.modelData.key, checked ? "true" : "false")
                        }
                        // enum → combo
                        HComboBox {
                            visible: fieldRow.modelData.type === "enum"
                            Layout.fillWidth: true
                            model: fieldRow.modelData.choices
                            currentIndex: fieldRow.modelData.choices.indexOf(root.editOf(fieldRow.modelData.key))
                            activeFocusOnTab: true
                            onActivated: plugins.setDetailEdit(fieldRow.modelData.key, fieldRow.modelData.choices[index])
                        }
                        // string / number / json / secret → text
                        HTextField {
                            visible: ["string", "number", "json", "secret"].indexOf(fieldRow.modelData.type) !== -1
                            Layout.fillWidth: true
                            echoMode: fieldRow.modelData.is_secret ? TextInput.Password : TextInput.Normal
                            placeholderText: fieldRow.modelData.is_secret
                                             ? qsTr("Enter a new value") : ""
                            text: root.editOf(fieldRow.modelData.key)
                            activeFocusOnTab: true
                            onEditingFinished: plugins.setDetailEdit(fieldRow.modelData.key, text)
                        }
                    }
                }
            }
        }
        footer: RowLayout {
            Item { Layout.fillWidth: true }
            HButton {
                text: qsTr("Close")
                activeFocusOnTab: true
                onClicked: plugins.closeDetail()
            }
            HButton {
                visible: root.detailFields.length > 0
                text: root.detail && root.detail.saving ? qsTr("Saving…") : qsTr("Save Settings")
                enabled: root.detail !== null && !root.detail.saving && !root.detail.loading
                activeFocusOnTab: true
                onClicked: plugins.saveSettings()
            }
        }
    }
}
