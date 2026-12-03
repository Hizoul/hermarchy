// Card E3.9 skills section: the installed skills (filters, enable toggle,
// content editor with cancel-discards, uninstall behind a confirm) and the
// skills hub (search, sources + featured landing, install, preview + the
// advisory security scan). ALL state lives in the Skills bridge
// (`skills_bridge.rs`); this file only binds properties and forwards
// commands (AGENTS.md: QML is dumb). Colours come from Theme tokens only;
// cue tones arrive as semantic ids (accent|success|warning|error|neutral).
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

import click.mmb2.hermarchy 1.0

Item {
    id: root

    property bool discardOpen: false

    function toneColor(tone) {
        switch (tone) {
        case "accent": return Theme.colorAccent
        case "success": return Theme.colorSuccess
        case "warning": return Theme.colorWarning
        case "error": return Theme.colorError
        default: return Theme.colorTextDim
        }
    }

    function requestEditorClose() {
        if (skills.editorDirty)
            root.discardOpen = true
        else
            skills.closeEditor()
    }

    function closeDetail() {
        skills.clearPreview()
        skills.clearScan()
    }

    Component.onCompleted: {
        skills.activate("")
        skills.refresh()
    }

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: Theme.spaceMd
        spacing: Theme.spaceSm

        // ── header: sub-view tabs + actions ──
        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.spaceSm

            Label {
                text: qsTr("Skills")
                font.bold: true
                font.pixelSize: Theme.fontHeading
                color: Theme.colorText
            }

            Item { Layout.fillWidth: true }

            HButton {
                text: qsTr("Installed")
                highlighted: skills.view === "installed"
                activeFocusOnTab: true
                onClicked: skills.setView("installed")
            }

            HButton {
                text: qsTr("Browse Hub")
                highlighted: skills.view === "hub"
                activeFocusOnTab: true
                onClicked: skills.setView("hub")
            }

            HButton {
                visible: skills.view === "installed"
                text: skills.updating ? qsTr("Updating…") : qsTr("Update from hub")
                enabled: !skills.updating
                activeFocusOnTab: true
                onClicked: skills.updateAll()
            }

            HButton {
                text: qsTr("Refresh")
                activeFocusOnTab: true
                onClicked: skills.view === "hub" ? skills.loadHubSources() : skills.refresh()
            }
        }

        Label {
            Layout.fillWidth: true
            visible: skills.toast !== ""
            text: skills.toast
            wrapMode: Text.WordWrap
            color: Theme.colorTextDim
            font.pixelSize: Theme.fontSmall
        }

        // ── the active sub-view (one page, two views — mobile's two tabs) ──
        Loader {
            Layout.fillWidth: true
            Layout.fillHeight: true
            sourceComponent: skills.view === "hub" ? hubView : installedView
        }
    }

    // ── installed view ──────────────────────────────────────────────────
    Component {
        id: installedView

        ColumnLayout {
            spacing: Theme.spaceSm

            RowLayout {
                Layout.fillWidth: true
                spacing: Theme.spaceSm

                HTextField {
                    Layout.fillWidth: true
                    placeholderText: qsTr("Search skills…")
                    text: skills.searchQuery
                    activeFocusOnTab: true
                    onTextEdited: skills.setSearchQuery(text)
                }

                HButton {
                    text: qsTr("All statuses")
                    highlighted: skills.status === "all"
                    activeFocusOnTab: true
                    onClicked: skills.setStatusFilter("all")
                }

                HButton {
                    text: qsTr("Enabled")
                    highlighted: skills.status === "enabled"
                    activeFocusOnTab: true
                    onClicked: skills.setStatusFilter("enabled")
                }

                HButton {
                    text: qsTr("Disabled")
                    highlighted: skills.status === "disabled"
                    activeFocusOnTab: true
                    onClicked: skills.setStatusFilter("disabled")
                }
            }

            Flow {
                Layout.fillWidth: true
                spacing: Theme.spaceXs

                Repeater {
                    model: skills.categories

                    delegate: HButton {
                        required property string modelData
                        text: modelData
                        highlighted: skills.activeCategory === modelData
                        activeFocusOnTab: true
                        onClicked: skills.setCategoryFilter(modelData)
                    }
                }
            }

            Flow {
                Layout.fillWidth: true
                spacing: Theme.spaceXs

                HButton {
                    text: qsTr("All sources")
                    highlighted: skills.activeSource === ""
                    activeFocusOnTab: true
                    onClicked: skills.setSourceFilter("")
                }

                Repeater {
                    model: skills.sources

                    delegate: HButton {
                        required property string modelData
                        text: modelData
                        highlighted: skills.activeSource === modelData
                        activeFocusOnTab: true
                        onClicked: skills.setSourceFilter(modelData)
                    }
                }
            }

            LoadingState {
                Layout.fillWidth: true
                visible: skills.loading
                subtitle: qsTr("Loading skills…")
            }

            ErrorState {
                Layout.fillWidth: true
                visible: skills.error !== "" && !skills.loading
                message: skills.error
                onRetry: skills.refresh()
            }

            EmptyState {
                Layout.fillWidth: true
                visible: !skills.loading && skills.error === "" && skills.skillNames.length === 0
                title: skills.totalInstalled === 0 ? qsTr("No skills found")
                                                   : qsTr("No skills match the filter")
                subtitle: skills.totalInstalled === 0
                          ? qsTr("Browse the hub to install skills.")
                          : qsTr("Try another category, source or status.")
            }

            HScrollView {
                id: smoothScroll4
                SmoothWheelHandler { flickable: smoothScroll4.contentItem }
                Layout.fillWidth: true
                Layout.fillHeight: true
                clip: true

                ColumnLayout {
                    width: parent.width
                    spacing: Theme.spaceXs

                    Repeater {
                        model: skills.skillNames.length

                        delegate: Rectangle {
                            id: skillCard
                            required property int index

                            Layout.fillWidth: true
                            implicitHeight: cardRow.implicitHeight + 2 * Theme.spaceSm
                            radius: Theme.radiusSm
                            color: Theme.colorSurface
                            border.width: 1
                            border.color: Theme.colorBorder

                            RowLayout {
                                id: cardRow
                                anchors.fill: parent
                                anchors.margins: Theme.spaceSm
                                spacing: Theme.spaceSm

                                ColumnLayout {
                                    Layout.fillWidth: true
                                    spacing: 2

                                    Label {
                                        text: skills.skillNames[skillCard.index]
                                        font.bold: true
                                        color: Theme.colorText
                                    }

                                    Label {
                                        Layout.fillWidth: true
                                        visible: text !== ""
                                        text: skills.skillDescriptions[skillCard.index]
                                        wrapMode: Text.WordWrap
                                        color: Theme.colorTextDim
                                        font.pixelSize: Theme.fontSmall
                                    }

                                    RowLayout {
                                        spacing: Theme.spaceSm

                                        Label {
                                            visible: text !== ""
                                            text: skills.skillCategories[skillCard.index]
                                            color: Theme.colorTextDim
                                            font.pixelSize: Theme.fontSmall
                                        }

                                        Label {
                                            visible: text !== ""
                                            text: skills.skillSourceLabels[skillCard.index]
                                            color: root.toneColor(skills.skillSourceTones[skillCard.index])
                                            font.pixelSize: Theme.fontSmall
                                        }
                                    }
                                }

                                HSwitch {
                                    checked: skills.skillEnabled[skillCard.index] === "true"
                                    enabled: skills.toggling === ""
                                    activeFocusOnTab: true
                                    onToggled: {
                                        skills.toggle(skills.skillNames[skillCard.index], checked)
                                        // Re-bind: the engine re-lists on success, so the
                                        // switch follows the server, never a stale flip.
                                        checked = Qt.binding(function () {
                                            return skills.skillEnabled[skillCard.index] === "true"
                                        })
                                    }
                                }

                                HButton {
                                    text: skills.skillLocked[skillCard.index] === "true"
                                          ? qsTr("Unlock") : qsTr("Lock")
                                    enabled: skills.locking === ""
                                    activeFocusOnTab: true
                                    onClicked: skills.setLocked(skills.skillNames[skillCard.index],
                                                                skills.skillLocked[skillCard.index] !== "true")
                                }

                                HButton {
                                    text: qsTr("Edit")
                                    activeFocusOnTab: true
                                    onClicked: skills.openEditor(skills.skillNames[skillCard.index])
                                }

                                HButton {
                                    visible: skills.skillUninstallable[skillCard.index] === "true"
                                    enabled: skills.uninstalling === ""
                                    text: skills.uninstalling === skills.skillNames[skillCard.index]
                                          ? qsTr("Uninstalling…") : qsTr("Uninstall")
                                    activeFocusOnTab: true
                                    onClicked: skills.requestUninstall(skills.skillNames[skillCard.index])
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // ── hub view ────────────────────────────────────────────────────────
    Component {
        id: hubView

        ColumnLayout {
            spacing: Theme.spaceSm

            RowLayout {
                Layout.fillWidth: true
                spacing: Theme.spaceSm

                HTextField {
                    id: hubField
                    Layout.fillWidth: true
                    placeholderText: qsTr("Search skill hub…")
                    text: skills.hubQuery
                    activeFocusOnTab: true
                    onAccepted: {
                        if (text.trim() !== "" && !skills.hubSearching)
                            skills.hubSearch(text.trim())
                    }
                }

                HButton {
                    text: qsTr("Search Hub")
                    enabled: hubField.text.trim() !== "" && !skills.hubSearching
                    activeFocusOnTab: true
                    onClicked: skills.hubSearch(hubField.text.trim())
                }

                HButton {
                    text: qsTr("Clear")
                    visible: !skills.hubLanding
                    activeFocusOnTab: true
                    onClicked: {
                        hubField.text = ""
                        skills.hubSearch("")
                    }
                }
            }

            Label {
                visible: skills.hubSearching
                text: qsTr("Searching…")
                color: Theme.colorTextDim
            }

            Label {
                Layout.fillWidth: true
                visible: skills.hubSearchError !== ""
                text: skills.hubSearchError
                wrapMode: Text.WordWrap
                color: Theme.colorError
            }

            Label {
                Layout.fillWidth: true
                visible: !skills.hubLanding && skills.hubSourceCounts !== ""
                text: skills.hubSourceCounts
                color: Theme.colorTextDim
                font.pixelSize: Theme.fontSmall
            }

            Label {
                Layout.fillWidth: true
                visible: !skills.hubLanding && skills.hubTimedOut !== ""
                text: qsTr("Timed out: %1").arg(skills.hubTimedOut)
                color: Theme.colorWarning
                font.pixelSize: Theme.fontSmall
            }

            // ── landing: sources + featured (before any search) ──
            HScrollView {
                id: smoothScroll3
                SmoothWheelHandler { flickable: smoothScroll3.contentItem }
                Layout.fillWidth: true
                Layout.fillHeight: true
                clip: true
                visible: skills.hubLanding

                ColumnLayout {
                    width: parent.width
                    spacing: Theme.spaceSm

                    Label {
                        text: qsTr("Connected sources")
                        font.bold: true
                        color: Theme.colorText
                        visible: skills.hubSourceLabels.length > 0
                    }

                    Flow {
                        Layout.fillWidth: true
                        spacing: Theme.spaceXs

                        Repeater {
                            model: skills.hubSourceLabels.length

                            delegate: Rectangle {
                                required property int index
                                radius: Theme.radiusMd
                                color: Theme.colorSurface
                                border.width: 1
                                border.color: Theme.colorBorder
                                implicitWidth: chipText.implicitWidth + 2 * Theme.spaceSm
                                implicitHeight: chipText.implicitHeight + Theme.spaceXs

                                Label {
                                    id: chipText
                                    anchors.centerIn: parent
                                    text: skills.hubSourceLabels[index]
                                    color: root.toneColor(skills.hubSourceTones[index])
                                    font.pixelSize: Theme.fontSmall
                                }
                            }
                        }
                    }

                    LoadingState {
                        Layout.fillWidth: true
                        visible: skills.hubSourcesLoading
                        subtitle: qsTr("Loading sources…")
                    }

                    Label {
                        Layout.fillWidth: true
                        visible: skills.hubSourcesError !== ""
                        text: skills.hubSourcesError
                        wrapMode: Text.WordWrap
                        color: Theme.colorError
                    }

                    Label {
                        text: qsTr("Featured skills")
                        font.bold: true
                        color: Theme.colorText
                        visible: skills.hubFeaturedNames.length > 0
                    }

                    Repeater {
                        model: skills.hubFeaturedNames.length

                        delegate: Rectangle {
                            id: featuredCard
                            required property int index
                            Layout.fillWidth: true
                            implicitHeight: featuredRow.implicitHeight + 2 * Theme.spaceSm
                            radius: Theme.radiusSm
                            color: Theme.colorSurface
                            border.width: 1
                            border.color: Theme.colorBorder

                            RowLayout {
                                id: featuredRow
                                anchors.fill: parent
                                anchors.margins: Theme.spaceSm

                                ColumnLayout {
                                    Layout.fillWidth: true
                                    Label {
                                        text: skills.hubFeaturedNames[featuredCard.index]
                                        font.bold: true
                                        color: Theme.colorText
                                    }
                                    Label {
                                        Layout.fillWidth: true
                                        visible: text !== ""
                                        text: skills.hubFeaturedDescriptions[featuredCard.index]
                                        wrapMode: Text.WordWrap
                                        color: Theme.colorTextDim
                                        font.pixelSize: Theme.fontSmall
                                    }
                                }

                                HButton {
                                    text: qsTr("Details")
                                    activeFocusOnTab: true
                                    onClicked: skills.preview(skills.hubFeaturedIdentifiers[featuredCard.index])
                                }

                                HButton {
                                    text: qsTr("Install")
                                    enabled: skills.installing === ""
                                    activeFocusOnTab: true
                                    onClicked: skills.install(skills.hubFeaturedIdentifiers[featuredCard.index])
                                }
                            }
                        }
                    }

                    EmptyState {
                        Layout.fillWidth: true
                        visible: !skills.hubSourcesLoading && skills.hubFeaturedNames.length === 0
                                 && skills.hubSourceLabels.length === 0
                        title: qsTr("Search the hub above")
                        subtitle: qsTr("Browse installable skills from the connected sources.")
                    }
                }
            }

            // ── results ──
            HScrollView {
                id: smoothScroll2
                SmoothWheelHandler { flickable: smoothScroll2.contentItem }
                Layout.fillWidth: true
                Layout.fillHeight: true
                clip: true
                visible: !skills.hubLanding

                ColumnLayout {
                    width: parent.width
                    spacing: Theme.spaceXs

                    EmptyState {
                        Layout.fillWidth: true
                        visible: !skills.hubSearching && skills.hubSearchError === ""
                                 && skills.hubNames.length === 0
                        title: qsTr("No skills found in hub")
                    }

                    Repeater {
                        model: skills.hubNames.length

                        delegate: Rectangle {
                            id: hubCard
                            required property int index
                            Layout.fillWidth: true
                            implicitHeight: hubRow.implicitHeight + 2 * Theme.spaceSm
                            radius: Theme.radiusSm
                            color: Theme.colorSurface
                            border.width: 1
                            border.color: Theme.colorBorder

                            RowLayout {
                                id: hubRow
                                anchors.fill: parent
                                anchors.margins: Theme.spaceSm
                                spacing: Theme.spaceSm

                                ColumnLayout {
                                    Layout.fillWidth: true
                                    spacing: 2

                                    Label {
                                        text: skills.hubNames[hubCard.index]
                                        font.bold: true
                                        color: Theme.colorText
                                    }
                                    Label {
                                        Layout.fillWidth: true
                                        visible: text !== ""
                                        text: skills.hubDescriptions[hubCard.index]
                                        wrapMode: Text.WordWrap
                                        maximumLineCount: 3
                                        elide: Text.ElideRight
                                        color: Theme.colorTextDim
                                        font.pixelSize: Theme.fontSmall
                                    }
                                    RowLayout {
                                        spacing: Theme.spaceSm
                                        Label {
                                            visible: text !== ""
                                            text: skills.hubSourceCues[hubCard.index]
                                            color: root.toneColor(skills.hubSourceCueTones[hubCard.index])
                                            font.pixelSize: Theme.fontSmall
                                        }
                                        Label {
                                            visible: text !== ""
                                            text: skills.hubCategories[hubCard.index]
                                            color: Theme.colorTextDim
                                            font.pixelSize: Theme.fontSmall
                                        }
                                        Label {
                                            visible: text !== ""
                                            text: skills.hubTrustLevels[hubCard.index]
                                            color: Theme.colorTextDim
                                            font.pixelSize: Theme.fontSmall
                                        }
                                        Label {
                                            visible: skills.hubInstalled[hubCard.index] === "true"
                                            text: qsTr("Installed") + (skills.hubInstalledVerdicts[hubCard.index] !== ""
                                                  ? " · " + skills.hubInstalledVerdicts[hubCard.index] : "")
                                            color: Theme.colorSuccess
                                            font.pixelSize: Theme.fontSmall
                                        }
                                    }
                                }

                                HButton {
                                    text: qsTr("Details")
                                    activeFocusOnTab: true
                                    onClicked: skills.preview(skills.hubIdentifiers[hubCard.index])
                                }

                                HButton {
                                    enabled: skills.installing === "" && skills.hubInstalled[hubCard.index] !== "true"
                                    text: skills.hubInstalled[hubCard.index] === "true" ? qsTr("Installed")
                                          : skills.installing === skills.hubIdentifiers[hubCard.index]
                                            ? qsTr("Installing…") : qsTr("Install")
                                    activeFocusOnTab: true
                                    onClicked: skills.install(skills.hubIdentifiers[hubCard.index])
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // ── content editor (SkillEditorDialog: read → edit → save) ──────────
    HPopup {
        id: editorPopup
        modal: true
        focus: true
        closePolicy: Popup.NoAutoClose
        visible: skills.editorOpen
        anchors.centerIn: parent
        width: Math.min(root.width - 2 * Theme.spaceLg, 720)
        height: Math.min(root.height - 2 * Theme.spaceLg, 560)
        padding: Theme.spaceMd

        background: Rectangle {
            color: Theme.colorSurface
            border.width: 1
            border.color: Theme.colorBorder
            radius: Theme.radiusSm
        }

        contentItem: ColumnLayout {
            spacing: Theme.spaceSm

            Label {
                text: qsTr("Edit: %1").arg(skills.editorName)
                font.bold: true
                color: Theme.colorText
            }

            Loader {
                Layout.fillWidth: true
                Layout.fillHeight: true
                active: skills.editorOpen

                sourceComponent: HTextArea {
                    text: skills.editorText
                    readOnly: skills.editorLoading || skills.editorSaving
                    placeholderText: skills.editorLoading ? qsTr("Loading…") : qsTr("Enter skill content…")
                    wrapMode: TextEdit.Wrap
                    font.family: Theme.fontMonoFamily
                    font.pixelSize: Theme.fontSmall
                    activeFocusOnTab: true
                    Keys.onEscapePressed: root.requestEditorClose()
                    onTextChanged: {
                        if (!readOnly && text !== skills.editorText)
                            skills.editorSetText(text)
                    }
                }
            }

            Label {
                Layout.fillWidth: true
                visible: skills.editorError !== ""
                text: skills.editorError
                wrapMode: Text.WordWrap
                color: Theme.colorError
            }

            RowLayout {
                Layout.fillWidth: true
                spacing: Theme.spaceSm

                Item { Layout.fillWidth: true }

                HButton {
                    text: qsTr("Cancel")
                    activeFocusOnTab: true
                    onClicked: root.requestEditorClose()
                }

                HButton {
                    text: skills.editorSaving ? qsTr("Saving…") : qsTr("Save")
                    enabled: skills.editorDirty && !skills.editorSaving && !skills.editorLoading
                    highlighted: true
                    activeFocusOnTab: true
                    onClicked: skills.saveEditor()
                }
            }
        }
    }

    // ── discard confirm (cancel with unsaved changes) ──
    HPopup {
        id: discardPopup
        modal: true
        closePolicy: Popup.NoAutoClose
        visible: root.discardOpen
        anchors.centerIn: parent
        padding: Theme.spaceMd

        background: Rectangle {
            color: Theme.colorSurface
            border.width: 1
            border.color: Theme.colorBorder
            radius: Theme.radiusSm
        }

        contentItem: ColumnLayout {
            spacing: Theme.spaceSm

            Label {
                text: qsTr("Discard changes?")
                font.bold: true
                color: Theme.colorText
            }

            Label {
                text: qsTr("You have unsaved changes. Are you sure you want to discard them?")
                wrapMode: Text.WordWrap
                color: Theme.colorTextDim
            }

            RowLayout {
                Layout.fillWidth: true
                Item { Layout.fillWidth: true }
                HButton {
                    text: qsTr("Keep editing")
                    activeFocusOnTab: true
                    onClicked: root.discardOpen = false
                }
                HButton {
                    text: qsTr("Discard")
                    activeFocusOnTab: true
                    onClicked: {
                        root.discardOpen = false
                        skills.closeEditor()
                    }
                }
            }
        }
    }

    // ── uninstall confirm (the engine refuses any write without it) ──
    HPopup {
        id: uninstallPopup
        modal: true
        closePolicy: Popup.NoAutoClose
        visible: skills.uninstallPending !== ""
        anchors.centerIn: parent
        padding: Theme.spaceMd

        background: Rectangle {
            color: Theme.colorSurface
            border.width: 1
            border.color: Theme.colorBorder
            radius: Theme.radiusSm
        }

        contentItem: ColumnLayout {
            spacing: Theme.spaceSm

            Label {
                text: qsTr("Uninstall %1?").arg(skills.uninstallPending)
                font.bold: true
                color: Theme.colorText
            }

            Label {
                text: qsTr("The hub skill is removed from the connected profile.")
                wrapMode: Text.WordWrap
                color: Theme.colorTextDim
            }

            RowLayout {
                Layout.fillWidth: true
                Item { Layout.fillWidth: true }
                HButton {
                    text: qsTr("Cancel")
                    activeFocusOnTab: true
                    onClicked: skills.cancelUninstall()
                }
                HButton {
                    text: qsTr("Uninstall")
                    highlighted: true
                    activeFocusOnTab: true
                    onClicked: skills.confirmUninstall()
                }
            }
        }
    }

    // ── hub detail: full preview + the advisory scan (never installs) ──
    HPopup {
        id: detailPopup
        modal: true
        closePolicy: Popup.NoAutoClose
        visible: skills.previewIdentifier !== ""
        anchors.centerIn: parent
        width: Math.min(root.width - 2 * Theme.spaceLg, 640)
        height: Math.min(root.height - 2 * Theme.spaceLg, 600)
        padding: Theme.spaceMd

        background: Rectangle {
            color: Theme.colorSurface
            border.width: 1
            border.color: Theme.colorBorder
            radius: Theme.radiusSm
        }

        contentItem: ColumnLayout {
            spacing: Theme.spaceSm
            Keys.onEscapePressed: root.closeDetail()

            Label {
                Layout.fillWidth: true
                text: skills.previewIdentifier
                font.bold: true
                elide: Text.ElideMiddle
                color: Theme.colorText
            }

            LoadingState {
                Layout.fillWidth: true
                visible: skills.previewLoading
                subtitle: qsTr("Loading preview…")
            }

            Label {
                Layout.fillWidth: true
                visible: skills.previewError !== ""
                text: skills.previewError
                wrapMode: Text.WordWrap
                color: Theme.colorError
            }

            HScrollView {
                id: smoothScroll1
                SmoothWheelHandler { flickable: smoothScroll1.contentItem }
                Layout.fillWidth: true
                Layout.fillHeight: true
                clip: true
                visible: !skills.previewLoading && skills.previewText !== ""

                Label {
                    width: parent.width
                    text: skills.previewText
                    wrapMode: Text.WordWrap
                    color: Theme.colorTextDim
                    font.family: Theme.fontMonoFamily
                    font.pixelSize: Theme.fontSmall
                }
            }

            RowLayout {
                Layout.fillWidth: true
                spacing: Theme.spaceSm

                HButton {
                    text: skills.scanLoading ? qsTr("Scanning…") : qsTr("Scan")
                    enabled: !skills.scanLoading
                    activeFocusOnTab: true
                    onClicked: skills.scan(skills.previewIdentifier)
                }

                Label {
                    visible: skills.scanPresent && skills.scanVerdict !== ""
                    text: skills.scanVerdict
                    color: root.toneColor(skills.scanVerdictTone)
                    font.bold: true
                }

                Label {
                    visible: skills.scanPresent && skills.scanPolicyLabel !== ""
                    text: skills.scanPolicyLabel
                    color: root.toneColor(skills.scanPolicyTone)
                    font.bold: true
                }
            }

            Label {
                Layout.fillWidth: true
                visible: skills.scanError !== ""
                text: skills.scanError
                wrapMode: Text.WordWrap
                color: Theme.colorError
            }

            Repeater {
                model: skills.scanPresent ? skills.scanLines : []

                delegate: Label {
                    required property string modelData
                    Layout.fillWidth: true
                    text: modelData
                    wrapMode: Text.WordWrap
                    color: Theme.colorTextDim
                    font.pixelSize: Theme.fontSmall
                }
            }

            RowLayout {
                Layout.fillWidth: true
                Item { Layout.fillWidth: true }
                HButton {
                    text: qsTr("Close")
                    activeFocusOnTab: true
                    onClicked: root.closeDetail()
                }
            }
        }
    }
}
