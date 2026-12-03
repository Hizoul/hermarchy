// Card E2.2 cron screen + E2.3 editor: the CronJobs list over the REST
// engine — rows built from the CronJobDisplayState port (state badge, run
// status, next run, humanized + raw schedule, the missed-fire cue), quick
// actions (pause/resume/trigger, delete ONLY through the confirm dialog),
// and (E2.3) the in-screen editor overlay: create + update over the REST
// engine, blueprint start-from slots, the delivery picker, run-continuity,
// and the monitor-mode section with the mutual-exclusion behavior.
// ALL state and logic live in the Cron bridge (AGENTS.md: QML is dumb);
// this file only binds properties and forwards commands.
//
// The `cron.changed` silent re-list is ENGINE-side (own ws → snapshot);
// this page adds no refresh mechanics beyond the retry/manual refresh op.
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

import click.mmb2.hermarchy 1.0

Item {
    id: root

    // The editor's discard-confirm arm (QML-local, mobile showDiscardConfirm
    // parity — hasChanges && !isNew from the ENGINE's editorDirty).
    property bool editorDiscardPending: false

    // Page (re)creation: attach the REST transport to the SELECTED profile
    // ("") like the sessions/logs pages, then load the fresh list (mobile
    // LaunchedEffect loadCronJobs parity).
    Component.onCompleted: {
        cron.activate("")
        cron.refresh()
    }

    // Navigation through the registry table (ChatScreen pattern).
    function gotoScreen(screenId) {
        for (var i = 0; i < shell.screenIds.length; ++i) {
            if (shell.screenIds[i] === screenId) {
                shell.navTo(i)
                return
            }
        }
    }

    // The editor's cancel/back affordance (mobile dialog onDismissRequest
    // 405-412): edits with changes confirm first; new jobs close directly.
    function editorCancel() {
        if (cron.editorDirty && !cron.editorIsNew)
            root.editorDiscardPending = true
        else
            cron.closeEditor()
    }

    // The discard dialog's Discard button (mobile parity 675-684).
    function editorDiscard() {
        root.editorDiscardPending = false
        cron.closeEditor()
    }

    // The deliver picker (mobile DeliverField 892-952, translated): a text
    // field + the backend options as chips — picking fills the field;
    // typed text keeps the legacy free-text behaviour (telegram:chat_id).
    component DeliverField: ColumnLayout {
        id: deliverRoot
        required property string labelText
        required property string value
        required property var setValue

        spacing: Theme.spaceXs

        Label {
            text: deliverRoot.labelText
            font.bold: true
            font.pixelSize: Theme.fontSmall
            color: Theme.colorText
        }
        HTextField {
            Layout.fillWidth: true
            activeFocusOnTab: true
            text: deliverRoot.value
            onTextChanged: deliverRoot.setValue(text)
        }
        Flow {
            Layout.fillWidth: true
            spacing: Theme.spaceXs

            Repeater {
                model: cron.editorDeliveryOptions.length

                delegate: HToolButton {
                    id: deliverChip
                    required property int index
                    text: cron.editorDeliveryNames[deliverChip.index]
                    font.pixelSize: Theme.fontSmall
                    activeFocusOnTab: true
                    onClicked: deliverRoot.setValue(
                                   cron.editorDeliveryOptions[deliverChip.index])
                }
            }
        }
    }

    // The state badge (mobile StatusBadge): a container-colored chip; the
    // slot token maps to the theme status pair.
    component StateBadge: Rectangle {
        id: badgeRoot
        required property string text
        required property string slot

        radius: Theme.radiusSm
        color: badgeRoot.slot === "success" ? Theme.colorSuccessContainer
             : badgeRoot.slot === "info" ? Theme.colorInfoContainer
             : badgeRoot.slot === "error" ? Theme.colorErrorContainer
             : Theme.colorSurfaceSelected
        implicitWidth: badgeLabel.implicitWidth + 2 * Theme.spaceXs
        implicitHeight: badgeLabel.implicitHeight + 2 * Theme.spaceXs / 2

        Label {
            id: badgeLabel
            anchors.centerIn: parent
            text: badgeRoot.text
            font.pixelSize: Theme.fontSmall
            color: badgeRoot.slot === "success" ? Theme.colorOnSuccess
                 : badgeRoot.slot === "info" ? Theme.colorOnInfo
                 : badgeRoot.slot === "error" ? Theme.colorOnError
                 : Theme.colorText
        }
    }

    // One quick action (mobile IconButton — desktop ToolButton shape with
    // the NavRail focus ring).
    component RowAction: HToolButton {
        id: actionRoot
        required property string label
        property color tint: Theme.colorText

        text: actionRoot.label
        font.pixelSize: Theme.fontSmall
        activeFocusOnTab: true

        background: Rectangle {
            radius: Theme.radiusSm
            color: actionRoot.hovered || actionRoot.activeFocus
                   ? Theme.colorSurfaceSelected : Theme.colorSurface
            border.width: actionRoot.activeFocus ? 1 : 0
            border.color: Theme.colorAccent
        }

        contentItem: Text {
            text: actionRoot.text
            color: actionRoot.tint
            font.pixelSize: Theme.fontSmall
            horizontalAlignment: Text.AlignHCenter
            verticalAlignment: Text.AlignVCenter
        }
    }

    ColumnLayout {
        anchors.fill: parent
        spacing: 0

        // ── header: title + count ──
        RowLayout {
            Layout.fillWidth: true
            Layout.margins: Theme.spaceSm
            spacing: Theme.spaceSm

            Label {
                Layout.fillWidth: true
                text: qsTr("Cron")
                elide: Text.ElideRight
                font.pixelSize: Theme.fontHeading
                font.bold: true
                color: Theme.colorText
            }
            Label {
                text: qsTr("%1 jobs").arg(cron.rowIds.length)
                color: Theme.colorTextDim
                font.pixelSize: Theme.fontSmall
            }
            HToolButton {
                text: qsTr("New job")
                activeFocusOnTab: true
                onClicked: cron.openEditorNew()
            }
            HToolButton {
                text: qsTr("Refresh")
                activeFocusOnTab: true
                onClicked: cron.refresh()
            }
        }

        // ── the LAST failed quick action (mobile toast copy; no toast
        // surface on the desktop shell — recorded delta) ──
        Label {
            Layout.fillWidth: true
            Layout.leftMargin: Theme.spaceSm
            Layout.rightMargin: Theme.spaceSm
            visible: cron.actionError.length > 0
            text: cron.actionError
            font.pixelSize: Theme.fontSmall
            color: Theme.colorError
            wrapMode: Text.Wrap
        }

        // ── the LAST successful stop's report (mobile stop toast copy) ──
        Label {
            Layout.fillWidth: true
            Layout.leftMargin: Theme.spaceSm
            Layout.rightMargin: Theme.spaceSm
            visible: cron.actionNotice.length > 0
            text: cron.actionNotice
            font.pixelSize: Theme.fontSmall
            color: Theme.colorTextDim
            wrapMode: Text.Wrap
        }

        ErrorState {
            Layout.fillWidth: true
            visible: cron.error.length > 0
            message: cron.error
            // The connect screen owns re-auth (T7); only a STALE cron
            // credential routes back there (sessions/logs parity).
            onRetry: cron.errorAuthStale ? root.gotoScreen("connect") : cron.refresh()
        }

        LoadingState {
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: cron.loading && cron.rowIds.length === 0
                     && cron.error.length === 0
            subtitle: qsTr("Loading cron jobs…")
        }

        EmptyState {
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: !cron.loading && cron.rowIds.length === 0
                     && cron.error.length === 0
            title: qsTr("No cron jobs")
            subtitle: qsTr("Scheduled tasks from Hermes will appear here.")
            // Mobile empty-state create affordance (CronJobsScreen.kt:129)
            // — opens the editor.
            showAction: true
            actionLabel: qsTr("New job")
            onAction: cron.openEditorNew()
        }

        // ── the jobs list (wire order kept as-is — the gateway returns the
        // store's own order — mobile LazyColumn key = job.id parity) ──
        Flickable {
            SmoothWheelHandler { flickable: listFlickable }
            id: listFlickable
            visible: cron.rowIds.length > 0
                     && cron.error.length === 0
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            contentWidth: width
            contentHeight: listColumn.height

            Column {
                id: listColumn
                x: Theme.spaceSm
                width: listFlickable.width - 2 * Theme.spaceSm
                spacing: Theme.spaceXs

                Repeater {
                    model: cron.rowIds.length

                    delegate: Rectangle {
                        id: jobCard
                        required property int index

                        width: listColumn.width
                        implicitHeight: jobCol.implicitHeight + 2 * Theme.spaceSm
                        radius: Theme.radiusSm
                        color: Theme.colorSurface
                        border.width: 1
                        border.color: Theme.colorBorder

                        ColumnLayout {
                            id: jobCol
                            x: Theme.spaceSm
                            width: jobCard.width - 2 * Theme.spaceSm
                            y: Theme.spaceSm
                            spacing: Theme.spaceXs

                            // ── name + state badge ──
                            RowLayout {
                                Layout.fillWidth: true
                                spacing: Theme.spaceXs

                                Text {
                                    Layout.fillWidth: true
                                    text: cron.rowNames[jobCard.index]
                                    elide: Text.ElideRight
                                    font.pixelSize: Theme.fontDefault
                                    font.bold: true
                                    color: Theme.colorText
                                }
                                StateBadge {
                                    text: cron.rowBadges[jobCard.index]
                                    slot: cron.rowSlots[jobCard.index]
                                }
                            }

                            // ── run status + next run (desktop row adds:
                            // the card lock put these inline) ──
                            RowLayout {
                                Layout.fillWidth: true
                                spacing: Theme.spaceXs

                                Text {
                                    visible: cron.rowRuns[jobCard.index].length > 0
                                    text: qsTr("Last run: %1").arg(
                                              cron.rowRuns[jobCard.index])
                                    elide: Text.ElideRight
                                    font.pixelSize: Theme.fontSmall
                                    color: Theme.colorTextDim
                                }
                                Text {
                                    visible: cron.rowNexts[jobCard.index].length > 0
                                    text: qsTr("Next: %1").arg(
                                              cron.rowNexts[jobCard.index])
                                    elide: Text.ElideRight
                                    font.pixelSize: Theme.fontSmall
                                    color: Theme.colorTextDim
                                }
                            }

                            // ── schedules: humanized, then the raw alias ──
                            Text {
                                Layout.fillWidth: true
                                visible: cron.rowScheduleHuman[jobCard.index].length > 0
                                text: cron.rowScheduleHuman[jobCard.index]
                                elide: Text.ElideRight
                                font.pixelSize: Theme.fontSmall
                                color: Theme.colorTextDim
                            }
                            Text {
                                Layout.fillWidth: true
                                visible: cron.rowScheduleRaw[jobCard.index].length > 0
                                text: cron.rowScheduleRaw[jobCard.index]
                                elide: Text.ElideRight
                                font.pixelSize: Theme.fontSmall
                                color: Theme.colorTextDim
                                opacity: 0.7
                            }

                            // ── the missed-fire cue (backend stamp) ──
                            Text {
                                Layout.fillWidth: true
                                visible: cron.rowFires[jobCard.index].length > 0
                                text: cron.rowFires[jobCard.index]
                                font.pixelSize: Theme.fontSmall
                                color: Theme.colorError
                                wrapMode: Text.Wrap
                            }

                            // ── quick actions (right-aligned, mobile row
                            // shape; edit joins with E2.3's editor) ──
                            RowLayout {
                                Layout.fillWidth: true
                                spacing: Theme.spaceXs

                                Item { Layout.fillWidth: true; height: 1 }
                                // Mobile isRunInFlight: the cue + Stop (cancel
                                // the in-flight run).
                                Label {
                                    visible: cron.rowCanCancel[jobCard.index] === "true"
                                    text: qsTr("Running")
                                    font.pixelSize: Theme.fontSmall
                                    color: Theme.colorInfo
                                }
                                RowAction {
                                    visible: cron.rowCanCancel[jobCard.index] === "true"
                                    label: qsTr("Stop")
                                    tint: Theme.colorError
                                    onClicked: cron.cancel(cron.rowIds[jobCard.index])
                                }
                                RowAction {
                                    visible: cron.rowCanPause[jobCard.index] === "true"
                                    label: qsTr("Pause")
                                    onClicked: cron.pause(cron.rowIds[jobCard.index])
                                }
                                RowAction {
                                    visible: cron.rowCanResume[jobCard.index] === "true"
                                    label: qsTr("Resume")
                                    onClicked: cron.resume(cron.rowIds[jobCard.index])
                                }
                                RowAction {
                                    label: qsTr("Run")
                                    onClicked: cron.trigger(cron.rowIds[jobCard.index])
                                }
                                RowAction {
                                    label: qsTr("Edit")
                                    onClicked: cron.openEditor(cron.rowIds[jobCard.index])
                                }
                                RowAction {
                                    label: qsTr("Delete")
                                    tint: Theme.colorError
                                    onClicked: cron.requestDelete(cron.rowIds[jobCard.index])
                                }
                            }
                        }
                    }
                }

                Item { width: 1; height: Theme.spaceMd }
            }
        }
    }

    // ── the delete confirm dialog (dumb; the TARGET lives in the
    // engine — mobile deleteTarget parity: one tap can never delete) ──
    Rectangle {
        id: confirmScrim
        anchors.fill: parent
        visible: cron.deleteTargetId.length > 0
        color: Theme.colorScrim

        Rectangle {
            id: confirmPanel
            width: Math.min(420, confirmScrim.width - 2 * Theme.spaceLg)
            height: confirmCol.implicitHeight + 2 * Theme.spaceMd
            radius: Theme.radiusSm
            color: Theme.colorSurface
            border.width: 1
            border.color: Theme.colorBorder
            anchors.centerIn: parent

            ColumnLayout {
                id: confirmCol
                x: Theme.spaceMd
                width: confirmPanel.width - 2 * Theme.spaceMd
                y: Theme.spaceMd
                spacing: Theme.spaceSm

                Label {
                    text: qsTr("Delete job?")
                    font.pixelSize: Theme.fontHeading
                    font.bold: true
                    color: Theme.colorText
                }
                Label {
                    Layout.fillWidth: true
                    text: qsTr("Delete \"%1\"? This can't be undone.").arg(
                              cron.deleteTargetName)
                    wrapMode: Text.Wrap
                    color: Theme.colorText
                }
                RowLayout {
                    Layout.fillWidth: true
                    spacing: Theme.spaceXs

                    Item { Layout.fillWidth: true; height: 1 }
                    HButton {
                        text: qsTr("Cancel")
                        activeFocusOnTab: true
                        onClicked: cron.cancelDelete()
                    }
                    HButton {
                        text: qsTr("Delete")
                        activeFocusOnTab: true
                        onClicked: cron.confirmDelete()
                    }
                }
            }
        }
    }

    // ── the editor overlay (E2.3 — mobile CronJobEditorDialog port; the
    // locked in-screen surface: NO new screens-table entry, no shell
    // shortcut) ──
    Rectangle {
        id: editorScrim
        anchors.fill: parent
        visible: cron.editorOpen
        color: Theme.colorScrim

        Rectangle {
            id: editorPanel
            width: Math.min(560, editorScrim.width - 2 * Theme.spaceLg)
            height: editorScrim.height - 2 * Theme.spaceLg
            radius: Theme.radiusSm
            color: Theme.colorSurface
            border.width: 1
            border.color: Theme.colorBorder
            anchors.centerIn: parent

            ColumnLayout {
                id: editorCol
                anchors.fill: parent
                anchors.margins: Theme.spaceMd
                spacing: Theme.spaceSm

                // ── header: title + cancel/back (mobile HermesScaffold
                // shape: title + back + Save action; the desktop's Cancel
                // is a plain affordance beside the title) ──
                RowLayout {
                    Layout.fillWidth: true
                    spacing: Theme.spaceXs

                    Label {
                        Layout.fillWidth: true
                        text: cron.editorIsNew
                              ? qsTr("New Cron Job") : qsTr("Edit Cron Job")
                        elide: Text.ElideRight
                        font.pixelSize: Theme.fontHeading
                        font.bold: true
                        color: Theme.colorText
                    }
                    HToolButton {
                        text: qsTr("Cancel")
                        activeFocusOnTab: true
                        onClicked: root.editorCancel()
                    }
                }

                // ── the load state (mobile: the edit-open GET in flight) ──
                LoadingState {
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    visible: cron.editorLoading
                    subtitle: qsTr("Loading job…")
                }

                // ── the form (scrolls like mobile's verticalScroll column) ──
                HScrollView {
                    SmoothWheelHandler { flickable: editorScroll.contentItem }
                    id: editorScroll
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    visible: !cron.editorLoading && cron.editorOpen
                    contentWidth: availableWidth
                    clip: true

                    ColumnLayout {
                        id: editorForm
                        x: 0
                        width: editorScroll.availableWidth
                        spacing: Theme.spaceSm

                        // ── the start-from blueprint picker (new jobs only;
                        // hidden while the catalog is empty/failed — mobile
                        // 483 gate) ──
                        ColumnLayout {
                            Layout.fillWidth: true
                            visible: cron.editorIsNew
                                     && cron.editorBlueprintKeys.length > 0
                            spacing: Theme.spaceXs

                            Label {
                                text: qsTr("Start from")
                                font.bold: true
                                font.pixelSize: Theme.fontSmall
                                color: Theme.colorText
                            }
                            HComboBox {
                                id: startFrom
                                Layout.fillWidth: true
                                activeFocusOnTab: true
                                // "Blank job" + the blueprint titles (mobile
                                // BlueprintStartFromDropdown 794-832).
                                model: [qsTr("Blank job")].concat(cron.editorBlueprintTitles)
                                currentIndex: cron.editorSelectedBlueprintKey === ""
                                              ? 0
                                              : cron.editorBlueprintKeys.indexOf(
                                                    cron.editorSelectedBlueprintKey) + 1
                                onActivated: function (index) {
                                    if (index === 0)
                                        cron.selectBlueprint("")
                                    else
                                        cron.selectBlueprint(
                                            cron.editorBlueprintKeys[index - 1])
                                }
                            }
                            Label {
                                Layout.fillWidth: true
                                visible: cron.editorBlueprintDescription.length > 0
                                text: cron.editorBlueprintDescription
                                wrapMode: Text.Wrap
                                font.pixelSize: Theme.fontSmall
                                color: Theme.colorTextDim
                            }
                        }

                        // ── blueprint slots mode: typed slots ONLY (the
                        // backend renders prompt + schedule from values,
                        // mobile 498-509) ──
                        Repeater {
                            model: cron.editorSlotNames.length
                            delegate: ColumnLayout {
                                id: slotCol
                                required property int index
                                readonly property string t: cron.editorSlotTypes[index]
                                readonly property string name: cron.editorSlotNames[index]

                                Layout.fillWidth: true
                                spacing: Theme.spaceXs

                                Label {
                                    font.bold: true
                                    font.pixelSize: Theme.fontSmall
                                    color: Theme.colorText
                                    text: cron.editorSlotLabels[slotCol.index]
                                }

                                // The deliver slot → the delivery picker
                                // (mobile BlueprintSlotField 843-852).
                                DeliverField {
                                    visible: name === "deliver"
                                    Layout.fillWidth: true
                                    labelText: cron.editorSlotLabels[slotCol.index]
                                    value: cron.editorSlotValues[slotCol.index]
                                    setValue: function (v) {
                                        cron.setBlueprintValue(
                                            cron.editorSlotNames[slotCol.index], v)
                                    }
                                }

                                // enum / weekdays slots → the options combo
                                // (mobile BlueprintSlotField 854-861).
                                HComboBox {
                                    visible: name !== "deliver"
                                             && (t === "enum" || t === "weekdays")
                                    Layout.fillWidth: true
                                    activeFocusOnTab: true
                                    model: cron.editorSlotOptions[slotCol.index] === ""
                                           ? []
                                           : cron.editorSlotOptions[slotCol.index].split("\n")
                                    currentIndex: model.indexOf(
                                                      cron.editorSlotValues[slotCol.index])
                                    onActivated: function (index) {
                                        cron.setBlueprintValue(
                                            cron.editorSlotNames[slotCol.index], model[index])
                                    }
                                }

                                // text slots (+ the time placeholder /
                                // the help line, mobile 863-888).
                                HTextField {
                                    visible: name !== "deliver" && t !== "enum"
                                             && t !== "weekdays"
                                    Layout.fillWidth: true
                                    activeFocusOnTab: true
                                    text: cron.editorSlotValues[slotCol.index]
                                    placeholderText: t === "time" ? qsTr("HH:MM") : ""
                                    onTextChanged: cron.setBlueprintValue(
                                                       cron.editorSlotNames[slotCol.index],
                                                       text)
                                }
                                Label {
                                    Layout.fillWidth: true
                                    visible: cron.editorSlotHelps[slotCol.index].length > 0
                                    text: cron.editorSlotHelps[slotCol.index]
                                    wrapMode: Text.Wrap
                                    font.pixelSize: Theme.fontSmall
                                    color: Theme.colorTextDim
                                }
                            }
                        }

                        // ── blank mode: the full field list (mobile 510-649) ──
                        ColumnLayout {
                            Layout.fillWidth: true
                            visible: cron.editorSelectedBlueprintKey === ""
                            spacing: Theme.spaceSm

                            Label {
                                text: qsTr("Name")
                                font.bold: true
                                font.pixelSize: Theme.fontSmall
                                color: Theme.colorText
                            }
                            HTextField {
                                Layout.fillWidth: true
                                activeFocusOnTab: true
                                text: cron.editorName
                                onTextChanged: cron.setEditorField("name", text)
                            }

                            Label {
                                text: qsTr("Schedule")
                                font.bold: true
                                font.pixelSize: Theme.fontSmall
                                color: Theme.colorText
                            }
                            HTextField {
                                Layout.fillWidth: true
                                activeFocusOnTab: true
                                text: cron.editorSchedule
                                placeholderText: qsTr("e.g. 0 9 * * * or every 2h")
                                onTextChanged: cron.setEditorField("schedule", text)
                            }
                            Label {
                                visible: cron.editorScheduleError.length > 0
                                text: cron.editorScheduleError
                                font.pixelSize: Theme.fontSmall
                                color: Theme.colorError
                                wrapMode: Text.Wrap
                            }

                            Label {
                                text: qsTr("Prompt")
                                font.bold: true
                                font.pixelSize: Theme.fontSmall
                                color: Theme.colorText
                            }
                            HTextArea {
                                Layout.fillWidth: true
                                Layout.preferredHeight: 120
                                activeFocusOnTab: true
                                text: cron.editorPrompt
                                wrapMode: TextEdit.Wrap
                                onTextChanged: cron.setEditorField("prompt", text)
                            }

                            // Delivery (the mobile editable combo translates
                            // to a field + option chips; free text stays).
                            DeliverField {
                                Layout.fillWidth: true
                                labelText: qsTr("Delivery")
                                value: cron.editorDeliver
                                setValue: function (v) {
                                    cron.setEditorField("deliver", v)
                                }
                            }
                            Label {
                                Layout.fillWidth: true
                                text: qsTr("e.g. origin, local, all, or telegram:chat_id")
                                font.pixelSize: Theme.fontSmall
                                color: Theme.colorTextDim
                            }

                            Label {
                                text: qsTr("Skills")
                                font.bold: true
                                font.pixelSize: Theme.fontSmall
                                color: Theme.colorText
                            }
                            HTextArea {
                                Layout.fillWidth: true
                                Layout.preferredHeight: 100
                                activeFocusOnTab: true
                                text: cron.editorSkills
                                placeholderText: qsTr("One per line")
                                onTextChanged: cron.setEditorField("skills", text)
                            }

                            Label { text: qsTr("Model"); font.bold: true; font.pixelSize: Theme.fontSmall; color: Theme.colorText }
                            HTextField {
                                Layout.fillWidth: true
                                activeFocusOnTab: true
                                text: cron.editorModel
                                onTextChanged: cron.setEditorField("model", text)
                            }

                            Label { text: qsTr("Provider"); font.bold: true; font.pixelSize: Theme.fontSmall; color: Theme.colorText }
                            HTextField {
                                Layout.fillWidth: true
                                activeFocusOnTab: true
                                text: cron.editorProvider
                                onTextChanged: cron.setEditorField("provider", text)
                            }

                            Label { text: qsTr("Base URL"); font.bold: true; font.pixelSize: Theme.fontSmall; color: Theme.colorText }
                            HTextField {
                                Layout.fillWidth: true
                                activeFocusOnTab: true
                                text: cron.editorBaseUrl
                                onTextChanged: cron.setEditorField("base_url", text)
                            }

                            Label { text: qsTr("Script"); font.bold: true; font.pixelSize: Theme.fontSmall; color: Theme.colorText }
                            HTextField {
                                Layout.fillWidth: true
                                activeFocusOnTab: true
                                text: cron.editorScript
                                onTextChanged: cron.setEditorField("script", text)
                            }

                            Label { text: qsTr("Work Directory"); font.bold: true; font.pixelSize: Theme.fontSmall; color: Theme.colorText }
                            HTextField {
                                Layout.fillWidth: true
                                activeFocusOnTab: true
                                text: cron.editorWorkdir
                                onTextChanged: cron.setEditorField("workdir", text)
                            }

                            // Timezone (mobile 'Timezone'; blank = inherit).
                            Label { text: qsTr("Timezone"); font.bold: true; font.pixelSize: Theme.fontSmall; color: Theme.colorText }
                            HTextField {
                                Layout.fillWidth: true
                                activeFocusOnTab: true
                                text: cron.editorTimezone
                                placeholderText: qsTr("e.g. America/New_York or UTC (blank to inherit)")
                                onTextChanged: cron.setEditorField("timezone", text)
                            }

                            // Grace window (mobile: whole minutes 0..1440, blank = default).
                            Label { text: qsTr("Grace window (minutes)"); font.bold: true; font.pixelSize: Theme.fontSmall; color: Theme.colorText }
                            HTextField {
                                Layout.fillWidth: true
                                activeFocusOnTab: true
                                text: cron.editorGraceMinutes
                                placeholderText: qsTr("e.g. 30 (0 = never catch up, blank = default)")
                                onTextChanged: cron.setEditorField("grace_minutes", text)
                            }

                            // Missed-run policy (mobile dropdown: default / run / skip).
                            Label { text: qsTr("Missed-run policy"); font.bold: true; font.pixelSize: Theme.fontSmall; color: Theme.colorText }
                            HComboBox {
                                Layout.fillWidth: true
                                activeFocusOnTab: true
                                model: [qsTr("Default (follow system)"), qsTr("Run once on catch-up"), qsTr("Skip missed runs")]
                                currentIndex: cron.editorCatchUp === "run" ? 1
                                              : cron.editorCatchUp === "skip" ? 2
                                              : 0
                                onActivated: function (index) {
                                    const choice = index === 1 ? "run"
                                                   : index === 2 ? "skip" : "default"
                                    cron.setEditorField("catch_up", choice)
                                }
                            }

                            // No agent (mobile checkbox 611-625): monitor
                            // clears when it turns ON (engine rule).
                            HCheckBox {
                                Layout.fillWidth: true
                                activeFocusOnTab: true
                                text: qsTr("No agent (script-only)")
                                font.pixelSize: Theme.fontDefault
                                checked: cron.editorNoAgent
                                onToggled: cron.toggleNoAgent()
                            }

                            // Run continuity (mobile 627-649).
                            HCheckBox {
                                Layout.fillWidth: true
                                activeFocusOnTab: true
                                text: qsTr("Run continuity")
                                font.pixelSize: Theme.fontDefault
                                checked: cron.editorRunContinuity
                                onToggled: cron.toggleRunContinuity()
                            }
                            Label {
                                Layout.fillWidth: true
                                text: qsTr("Inject this job's previous output into each run")
                                font.pixelSize: Theme.fontSmall
                                color: Theme.colorTextDim
                            }

                            // Monitor mode (mobile MonitorModeSection;
                            // DISABLED for no-agent jobs — the backend
                            // rejects monitor + no_agent together).
                            Label {
                                text: qsTr("Monitor mode")
                                font.bold: true
                                font.pixelSize: Theme.fontSmall
                                color: Theme.colorText
                            }
                            HComboBox {
                                Layout.fillWidth: true
                                activeFocusOnTab: true
                                enabled: !cron.editorNoAgent
                                model: [qsTr("Off"), qsTr("Script"), qsTr("URL")]
                                currentIndex: cron.editorMonitorMode === "script" ? 1
                                              : cron.editorMonitorMode === "url" ? 2
                                              : 0
                                onActivated: function (index) {
                                    const mode = index === 1 ? "script"
                                                 : index === 2 ? "url" : "off"
                                    cron.setMonitorMode(mode)
                                }
                            }
                            HTextField {
                                Layout.fillWidth: true
                                activeFocusOnTab: true
                                enabled: !cron.editorNoAgent
                                visible: cron.editorMonitorMode === "script"
                                text: cron.editorMonitorScript
                                onTextChanged: cron.setEditorField("monitor_script", text)
                            }
                            Label {
                                visible: cron.editorMonitorMode === "script"
                                text: qsTr("Monitor script")
                                font.pixelSize: Theme.fontSmall
                                color: Theme.colorTextDim
                            }
                            HTextField {
                                Layout.fillWidth: true
                                activeFocusOnTab: true
                                enabled: !cron.editorNoAgent
                                visible: cron.editorMonitorMode === "url"
                                text: cron.editorMonitorUrl
                                onTextChanged: cron.setEditorField("monitor_url", text)
                            }
                            Label {
                                visible: cron.editorMonitorMode === "url"
                                text: qsTr("Monitor URL")
                                font.pixelSize: Theme.fontSmall
                                color: Theme.colorTextDim
                            }
                            Label {
                                Layout.fillWidth: true
                                text: qsTr("Agent runs only when the source output changes")
                                font.pixelSize: Theme.fontSmall
                                color: Theme.colorTextDim
                                wrapMode: Text.Wrap
                            }
                        }
                    }
                }

                // ── footer: the save outcome + Save action (mobile the
                // header's Save IconButton; toast copy → inline) ──
                RowLayout {
                    Layout.fillWidth: true
                    spacing: Theme.spaceXs

                    Label {
                        Layout.fillWidth: true
                        visible: cron.editorError.length > 0
                        text: cron.editorError
                        wrapMode: Text.Wrap
                        font.pixelSize: Theme.fontSmall
                        color: Theme.colorError
                    }
                    Item { Layout.fillWidth: true; visible: cron.editorError.length === 0; height: 1 }
                    HButton {
                        text: qsTr("Save")
                        activeFocusOnTab: true
                        enabled: !cron.editorSaving && !cron.editorLoading
                                 && cron.editorOpen
                        onClicked: cron.saveEditor()
                    }
                }
            }
        }
    }

    // ── the editor discard confirm (mobile showDiscardConfirm; only an
    // EDIT with changes asks — new jobs close directly) ──
    Rectangle {
        id: discardScrim
        anchors.fill: parent
        visible: root.editorDiscardPending && cron.editorOpen
                 && !cron.editorIsNew
        color: Theme.colorScrim

        Rectangle {
            id: discardPanel
            width: Math.min(420, discardScrim.width - 2 * Theme.spaceLg)
            implicitHeight: discardCol.implicitHeight + 2 * Theme.spaceMd
            radius: Theme.radiusSm
            color: Theme.colorSurface
            border.width: 1
            border.color: Theme.colorBorder
            anchors.centerIn: parent

            ColumnLayout {
                id: discardCol
                x: Theme.spaceMd
                width: discardPanel.width - 2 * Theme.spaceMd
                y: Theme.spaceMd
                spacing: Theme.spaceSm

                Label {
                    text: qsTr("Discard changes?")
                    font.pixelSize: Theme.fontHeading
                    font.bold: true
                    color: Theme.colorText
                }
                Label {
                    Layout.fillWidth: true
                    text: qsTr("You have unsaved changes. Discard them?")
                    wrapMode: Text.Wrap
                    color: Theme.colorText
                }
                RowLayout {
                    Layout.fillWidth: true
                    spacing: Theme.spaceXs

                    Item { Layout.fillWidth: true; height: 1 }
                    HButton {
                        text: qsTr("Cancel")
                        activeFocusOnTab: true
                        onClicked: root.editorDiscardPending = false
                    }
                    HButton {
                        text: qsTr("Discard")
                        activeFocusOnTab: true
                        onClicked: root.editorDiscard()
                    }
                }
            }
        }
    }
}