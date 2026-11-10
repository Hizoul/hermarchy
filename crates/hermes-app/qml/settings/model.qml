// Card E3.6 model section: the active-model info header, the main / aux /
// MoA assignment rows, the MoA editor and the model catalog picker — port of
// mobile ModelScreen.kt's settings card + ModelPickerDialog / MoaConfigDialog
// / AuxTasksDialog SEMANTICS (card rule: not their Compose shapes).
// ALL state lives in the ModelSettings bridge (`model_bridge.rs`); this file
// only binds properties and forwards commands (AGENTS.md: QML is dumb).
// Theme tokens only; every control is Tab-navigable.
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

import com.m57.rustyhermes 1.0

Item {
    id: root

    // Local view state only (what the rows expand to). The data is Rust's.
    property bool auxOpen: false
    property bool moaOpen: false
    property string newPresetName: ""

    Component.onCompleted: {
        modelSettings.activate("")
        modelSettings.refresh(false)
    }

    // Re-assert the Daybreak switch from the confirmed value on every model
    // push (the engine pushes after each write, accepted or refused).
    Connections {
        target: modelSettings
        function onModelChanged() {
            daybreakSwitch.checked = modelSettings.daybreakEnabled
        }
    }

    // The Daybreak switch, for the settings smoke's refused-write check.
    property alias daybreakToggle: daybreakSwitch

    // The catalog ComboBox: index 0 is "All providers" (filter = "").
    function providerChoices() {
        return [qsTr("All providers")].concat(modelSettings.providerNames)
    }

    function providerIndex() {
        if (modelSettings.pickerProvider === "")
            return 0
        const i = modelSettings.providerSlugs.indexOf(modelSettings.pickerProvider)
        return i < 0 ? 0 : i + 1
    }

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: Theme.spaceMd
        spacing: Theme.spaceSm

        // ── header: title + manual refresh + busy hint ──
        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.spaceSm

            Label {
                text: qsTr("Model")
                font.bold: true
                font.pixelSize: Theme.fontHeading
                color: Theme.colorText
            }

            Item { Layout.fillWidth: true }

            Label {
                visible: modelSettings.busy
                text: qsTr("Working…")
                color: Theme.colorTextDim
                font.pixelSize: Theme.fontSmall
            }

            HButton {
                text: qsTr("Refresh")
                enabled: !modelSettings.loading && !modelSettings.catalogLoading
                onClicked: modelSettings.refresh(true)
            }
        }

        // ── toast / inline error surface ──
        Label {
            Layout.fillWidth: true
            visible: modelSettings.toast !== ""
            text: modelSettings.toast
            color: Theme.colorAccent
            wrapMode: Text.Wrap
        }

        Label {
            Layout.fillWidth: true
            visible: modelSettings.error !== ""
            text: modelSettings.error
            color: Theme.colorError
            wrapMode: Text.Wrap
        }

        // ── first-load states (StateViews: loading / error / content) ──
        Loader {
            Layout.fillWidth: true
            Layout.fillHeight: true
            active: modelSettings.loading
            sourceComponent: LoadingState { subtitle: qsTr("Loading models…") }
        }

        Loader {
            Layout.fillWidth: true
            Layout.fillHeight: true
            active: !modelSettings.loading && modelSettings.error !== ""
                    && modelSettings.providerSlugs.length === 0
            sourceComponent: ErrorState {
                message: modelSettings.error
                onRetry: modelSettings.refresh(true)
            }
        }

        HScrollView {
            id: scroll
            visible: !modelSettings.loading
            Layout.fillWidth: true
            Layout.fillHeight: true
            contentWidth: availableWidth
            clip: true

            ColumnLayout {
                width: scroll.availableWidth
                spacing: Theme.spaceMd

                // ── active model info (card step 3) ──
                Rectangle {
                    Layout.fillWidth: true
                    implicitHeight: infoColumn.implicitHeight + 2 * Theme.spaceSm
                    radius: Theme.radiusSm
                    color: Theme.colorSurface
                    border.width: 1
                    border.color: Theme.colorBorder

                    ColumnLayout {
                        id: infoColumn
                        anchors.fill: parent
                        anchors.margins: Theme.spaceSm
                        spacing: Theme.spaceXs

                        Label {
                            text: qsTr("Active model")
                            font.bold: true
                            color: Theme.colorText
                        }

                        Label {
                            Layout.fillWidth: true
                            text: modelSettings.infoModel
                            color: Theme.colorText
                            wrapMode: Text.Wrap
                        }

                        Label {
                            Layout.fillWidth: true
                            visible: modelSettings.infoContext !== ""
                            text: modelSettings.infoContext
                            color: Theme.colorTextDim
                            font.pixelSize: Theme.fontSmall
                            wrapMode: Text.Wrap
                        }

                        Label {
                            Layout.fillWidth: true
                            visible: modelSettings.infoCapabilities !== ""
                            text: modelSettings.infoCapabilities
                            color: Theme.colorTextDim
                            font.pixelSize: Theme.fontSmall
                            wrapMode: Text.Wrap
                        }

                        Label {
                            Layout.fillWidth: true
                            text: qsTr("Worker profile %1: %2").arg(modelSettings.profileName || "—").arg(modelSettings.profileModel)
                            color: Theme.colorTextDim
                            font.pixelSize: Theme.fontSmall
                            wrapMode: Text.Wrap
                        }
                    }
                }

                // ── assignments: main / aux / MoA ──
                Rectangle {
                    Layout.fillWidth: true
                    implicitHeight: assignColumn.implicitHeight + 2 * Theme.spaceSm
                    radius: Theme.radiusSm
                    color: Theme.colorSurface
                    border.width: 1
                    border.color: Theme.colorBorder

                    ColumnLayout {
                        id: assignColumn
                        anchors.fill: parent
                        anchors.margins: Theme.spaceSm
                        spacing: Theme.spaceSm

                        // main
                        RowLayout {
                            Layout.fillWidth: true
                            spacing: Theme.spaceSm

                            Label {
                                text: qsTr("Main model")
                                color: Theme.colorText
                                Layout.preferredWidth: 160
                            }

                            Label {
                                Layout.fillWidth: true
                                text: modelSettings.mainLine
                                color: Theme.colorTextDim
                                wrapMode: Text.Wrap
                            }

                            HButton {
                                text: qsTr("Change")
                                onClicked: modelSettings.openPicker("main")
                            }
                        }

                        // aux summary + configure toggle
                        RowLayout {
                            Layout.fillWidth: true
                            spacing: Theme.spaceSm

                            Label {
                                text: qsTr("Auxiliary tasks")
                                color: Theme.colorText
                                Layout.preferredWidth: 160
                            }

                            Label {
                                Layout.fillWidth: true
                                text: modelSettings.auxSummary
                                color: Theme.colorTextDim
                            }

                            HButton {
                                text: root.auxOpen ? qsTr("Hide") : qsTr("Configure")
                                onClicked: root.auxOpen = !root.auxOpen
                            }
                        }

                        // aux rows (six fixed tasks)
                        ColumnLayout {
                            visible: root.auxOpen
                            Layout.fillWidth: true
                            Layout.leftMargin: Theme.spaceMd
                            spacing: Theme.spaceXs

                            Repeater {
                                model: modelSettings.auxKeys.length

                                delegate: RowLayout {
                                    id: auxRow
                                    required property int index
                                    Layout.fillWidth: true
                                    spacing: Theme.spaceSm

                                    ColumnLayout {
                                        Layout.fillWidth: true
                                        spacing: 0

                                        Label {
                                            text: modelSettings.auxLabels[auxRow.index]
                                                  + "  ·  " + modelSettings.auxHints[auxRow.index]
                                            color: Theme.colorText
                                            font.pixelSize: Theme.fontSmall
                                        }

                                        Label {
                                            text: modelSettings.auxValues[auxRow.index]
                                            color: modelSettings.auxAuto[auxRow.index] === "true"
                                                   ? Theme.colorTextDim : Theme.colorAccent
                                            font.pixelSize: Theme.fontSmall
                                            wrapMode: Text.Wrap
                                            Layout.fillWidth: true
                                        }
                                    }

                                    HButton {
                                        text: qsTr("Change")
                                        onClicked: modelSettings.openPicker("aux:" + modelSettings.auxKeys[auxRow.index])
                                    }
                                }
                            }

                            HButton {
                                text: qsTr("Reset all to auto")
                                enabled: !modelSettings.busy
                                onClicked: modelSettings.resetAux()
                            }
                        }

                        // MoA summary + configure toggle
                        RowLayout {
                            Layout.fillWidth: true
                            spacing: Theme.spaceSm

                            Label {
                                text: qsTr("MoA")
                                color: Theme.colorText
                                Layout.preferredWidth: 160
                            }

                            Label {
                                Layout.fillWidth: true
                                text: modelSettings.moaPresent ? modelSettings.moaSummary : qsTr("not loaded")
                                color: Theme.colorTextDim
                            }

                            HButton {
                                text: root.moaOpen ? qsTr("Hide") : qsTr("Configure")
                                enabled: modelSettings.moaPresent
                                onClicked: root.moaOpen = !root.moaOpen
                            }
                        }
                    }
                }

                // ── Daybreak (profile-wide; shown only when the catalog lists it) ──
                Rectangle {
                    visible: modelSettings.daybreakListed
                    Layout.fillWidth: true
                    implicitHeight: daybreakRow.implicitHeight + 2 * Theme.spaceSm
                    radius: Theme.radiusSm
                    color: Theme.colorSurface
                    border.width: 1
                    border.color: Theme.colorBorder

                    RowLayout {
                        id: daybreakRow
                        anchors.fill: parent
                        anchors.margins: Theme.spaceSm
                        spacing: Theme.spaceSm

                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: 0

                            Label {
                                text: qsTr("Daybreak")
                                color: Theme.colorText
                            }
                            Label {
                                Layout.fillWidth: true
                                text: qsTr("Profile-wide; applies on the models that support it")
                                color: Theme.colorTextDim
                                font.pixelSize: Theme.fontSmall
                                wrapMode: Text.Wrap
                            }
                        }

                        HSwitch {
                            id: daybreakSwitch
                            objectName: "daybreakSwitch"
                            // A click flips `checked`, which breaks the binding
                            // below. Every model push re-asserts the confirmed
                            // value (see Connections), so a refused write snaps
                            // the switch back to the profile's real state.
                            checked: modelSettings.daybreakEnabled
                            activeFocusOnTab: true
                            onToggled: modelSettings.setDaybreak(checked)
                        }
                    }
                }

                // ── MoA editor (draft; only Save touches the wire) ──
                Rectangle {
                    visible: root.moaOpen && modelSettings.moaPresent
                    Layout.fillWidth: true
                    implicitHeight: moaColumn.implicitHeight + 2 * Theme.spaceSm
                    radius: Theme.radiusSm
                    color: Theme.colorSurface
                    border.width: 1
                    border.color: Theme.colorBorder

                    ColumnLayout {
                        id: moaColumn
                        anchors.fill: parent
                        anchors.margins: Theme.spaceSm
                        spacing: Theme.spaceSm

                        Label {
                            text: qsTr("MoA presets")
                            font.bold: true
                            color: Theme.colorText
                        }

                        Flow {
                            Layout.fillWidth: true
                            spacing: Theme.spaceXs

                            Repeater {
                                model: modelSettings.moaPresets.length

                                delegate: HButton {
                                    id: presetButton
                                    required property int index
                                    text: modelSettings.moaPresets[presetButton.index]
                                    highlighted: modelSettings.moaSelected === text
                                    font.pixelSize: Theme.fontSmall
                                    onClicked: modelSettings.moaSelectPreset(text)
                                }
                            }
                        }

                        RowLayout {
                            Layout.fillWidth: true
                            spacing: Theme.spaceSm

                            Label {
                                text: qsTr("Default: %1").arg(modelSettings.moaDefault || qsTr("(none)"))
                                color: Theme.colorTextDim
                                font.pixelSize: Theme.fontSmall
                            }

                            Item { Layout.fillWidth: true }

                            HButton {
                                text: qsTr("Set as default")
                                enabled: modelSettings.moaPresets.length > 1
                                         && modelSettings.moaSelected !== modelSettings.moaDefault
                                onClicked: modelSettings.moaSetDefault()
                            }

                            HButton {
                                text: qsTr("Delete preset")
                                enabled: modelSettings.moaPresets.length > 1
                                onClicked: modelSettings.moaDeletePreset()
                            }
                        }

                        RowLayout {
                            Layout.fillWidth: true
                            spacing: Theme.spaceSm

                            HTextField {
                                id: newPreset
                                Layout.fillWidth: true
                                placeholderText: qsTr("New preset name")
                                text: root.newPresetName
                                onTextEdited: root.newPresetName = text
                            }

                            HButton {
                                text: qsTr("Add preset")
                                enabled: root.newPresetName.trim() !== ""
                                onClicked: {
                                    modelSettings.moaAddPreset(root.newPresetName)
                                    root.newPresetName = ""
                                    newPreset.text = ""
                                }
                            }
                        }

                        Label {
                            text: qsTr("Reference models")
                            font.bold: true
                            color: Theme.colorText
                        }

                        Repeater {
                            model: modelSettings.moaRefRows.length

                            delegate: RowLayout {
                                id: refRow
                                required property int index
                                Layout.fillWidth: true
                                spacing: Theme.spaceSm

                                Label {
                                    Layout.fillWidth: true
                                    text: "#" + (refRow.index + 1) + "  " + modelSettings.moaRefRows[refRow.index]
                                    color: Theme.colorText
                                    wrapMode: Text.Wrap
                                }

                                HButton {
                                    text: qsTr("Change")
                                    onClicked: modelSettings.openPicker("moa-ref:" + refRow.index)
                                }

                                HButton {
                                    text: qsTr("Remove")
                                    visible: modelSettings.moaRefRows.length > 1
                                    onClicked: modelSettings.moaRemoveReference(refRow.index)
                                }
                            }
                        }

                        RowLayout {
                            Layout.fillWidth: true
                            spacing: Theme.spaceSm

                            HButton {
                                text: qsTr("Add reference")
                                onClicked: modelSettings.moaAddReference()
                            }

                            Label {
                                Layout.fillWidth: true
                                text: qsTr("Aggregator: %1").arg(modelSettings.moaAggregator)
                                color: Theme.colorText
                                wrapMode: Text.Wrap
                            }

                            HButton {
                                text: qsTr("Change aggregator")
                                onClicked: modelSettings.openPicker("moa-agg")
                            }
                        }

                        HCheckBox {
                            text: qsTr("Preset enabled")
                            checked: modelSettings.moaEnabled
                            onToggled: modelSettings.moaSetEnabled(checked)
                        }

                        // preset knobs: a blank field is the provider default
                        GridLayout {
                            Layout.fillWidth: true
                            columns: 2
                            columnSpacing: Theme.spaceSm
                            rowSpacing: Theme.spaceXs

                            Label { text: qsTr("Reference temperature"); color: Theme.colorTextDim }
                            HTextField {
                                Layout.fillWidth: true
                                text: modelSettings.moaReferenceTemperature
                                placeholderText: qsTr("provider default")
                                onEditingFinished: modelSettings.moaSetField("reference_temperature", text)
                            }

                            Label { text: qsTr("Aggregator temperature"); color: Theme.colorTextDim }
                            HTextField {
                                Layout.fillWidth: true
                                text: modelSettings.moaAggregatorTemperature
                                placeholderText: qsTr("provider default")
                                onEditingFinished: modelSettings.moaSetField("aggregator_temperature", text)
                            }

                            Label { text: qsTr("Reference timeout (s)"); color: Theme.colorTextDim }
                            HTextField {
                                Layout.fillWidth: true
                                text: modelSettings.moaReferenceTimeout
                                placeholderText: qsTr("unset")
                                onEditingFinished: modelSettings.moaSetField("reference_timeout", text)
                            }

                            Label { text: qsTr("Max tokens"); color: Theme.colorTextDim }
                            HTextField {
                                Layout.fillWidth: true
                                text: modelSettings.moaMaxTokens
                                onEditingFinished: modelSettings.moaSetField("max_tokens", text)
                            }

                            Label { text: qsTr("Degraded reference policy"); color: Theme.colorTextDim }
                            HTextField {
                                Layout.fillWidth: true
                                text: modelSettings.moaDegradedPolicy
                                placeholderText: qsTr("loud")
                                onEditingFinished: modelSettings.moaSetField("degraded_reference_policy", text)
                            }

                            Label { text: qsTr("Fanout"); color: Theme.colorTextDim }
                            HTextField {
                                Layout.fillWidth: true
                                text: modelSettings.moaFanout
                                placeholderText: qsTr("unset")
                                onEditingFinished: modelSettings.moaSetField("fanout", text)
                            }
                        }

                        RowLayout {
                            Layout.fillWidth: true
                            spacing: Theme.spaceSm

                            Item { Layout.fillWidth: true }

                            HButton {
                                text: qsTr("Discard changes")
                                enabled: modelSettings.moaDirty
                                onClicked: modelSettings.moaDiscard()
                            }

                            HButton {
                                text: qsTr("Save MoA config")
                                enabled: modelSettings.moaDirty && !modelSettings.busy
                                onClicked: modelSettings.moaSave()
                            }
                        }
                    }
                }

                // ── the catalog picker (a click applies to the picker target) ──
                Rectangle {
                    Layout.fillWidth: true
                    implicitHeight: pickerColumn.implicitHeight + 2 * Theme.spaceSm
                    radius: Theme.radiusSm
                    color: Theme.colorSurface
                    border.width: 1
                    border.color: Theme.colorBorder

                    ColumnLayout {
                        id: pickerColumn
                        anchors.fill: parent
                        anchors.margins: Theme.spaceSm
                        spacing: Theme.spaceSm

                        RowLayout {
                            Layout.fillWidth: true
                            spacing: Theme.spaceSm

                            Label {
                                Layout.fillWidth: true
                                text: qsTr("Click a model to set: %1").arg(modelSettings.pickerTargetLabel)
                                font.bold: true
                                color: Theme.colorText
                                wrapMode: Text.Wrap
                            }

                            HButton {
                                text: qsTr("Back to worker profile")
                                enabled: modelSettings.pickerTargetKey !== "profile"
                                onClicked: modelSettings.closePicker()
                            }
                        }

                        RowLayout {
                            Layout.fillWidth: true
                            spacing: Theme.spaceSm

                            HComboBox {
                                id: providerBox
                                Layout.preferredWidth: 220
                                model: root.providerChoices()
                                currentIndex: root.providerIndex()
                                onActivated: (index) => modelSettings.setPickerProvider(
                                    index === 0 ? "" : modelSettings.providerSlugs[index - 1])
                            }

                            HTextField {
                                Layout.fillWidth: true
                                placeholderText: qsTr("Search models or providers")
                                text: modelSettings.pickerQuery
                                onTextEdited: modelSettings.setPickerQuery(text)
                            }
                        }

                        ListView {
                            id: catalogList
                            Layout.fillWidth: true
                            Layout.preferredHeight: Math.min(contentHeight, 320)
                            clip: true
                            spacing: Theme.spaceXs
                            model: modelSettings.pickerRowModels.length

                            delegate: ItemDelegate {
                                id: catalogRow
                                required property int index
                                width: catalogList.width
                                highlighted: false
                                activeFocusOnTab: true

                                background: Rectangle {
                                    radius: Theme.radiusSm
                                    color: catalogRow.hovered || catalogRow.activeFocus
                                           ? Theme.colorSurfaceHover : Theme.colorSurface
                                    border.width: catalogRow.activeFocus ? 1 : 0
                                    border.color: Theme.colorAccent
                                }

                                contentItem: ColumnLayout {
                                    spacing: 0

                                    Label {
                                        Layout.fillWidth: true
                                        text: modelSettings.pickerRowModels[catalogRow.index]
                                        color: Theme.colorText
                                        font.bold: true
                                        wrapMode: Text.Wrap
                                    }

                                    Label {
                                        Layout.fillWidth: true
                                        text: modelSettings.pickerRowProviderNames[catalogRow.index]
                                              + (modelSettings.pickerRowCues[catalogRow.index] !== ""
                                                 ? "  ·  " + modelSettings.pickerRowCues[catalogRow.index] : "")
                                        color: Theme.colorTextDim
                                        font.pixelSize: Theme.fontSmall
                                        wrapMode: Text.Wrap
                                    }

                                    // Provider usage chip (mobile ProviderUsageChip): a limit or
                                    // a low quota; empty and hidden while the provider is healthy.
                                    Label {
                                        Layout.fillWidth: true
                                        visible: modelSettings.pickerRowUsageTexts[catalogRow.index] !== ""
                                        text: modelSettings.pickerRowUsageTexts[catalogRow.index]
                                        color: modelSettings.pickerRowUsageLevels[catalogRow.index] === "warn"
                                               ? Theme.colorWarning : Theme.colorTextDim
                                        font.pixelSize: Theme.fontSmall
                                        wrapMode: Text.Wrap
                                    }
                                }

                                onClicked: modelSettings.pick(
                                    modelSettings.pickerRowProviders[catalogRow.index],
                                    modelSettings.pickerRowModels[catalogRow.index])
                            }
                        }

                        EmptyState {
                            Layout.fillWidth: true
                            visible: modelSettings.pickerRowModels.length === 0
                            title: qsTr("No models match")
                            subtitle: qsTr("Try another provider or clear the search.")
                        }
                    }
                }

                // ── expensive main-model confirm (mobile AlertDialog) ──
                Rectangle {
                    visible: modelSettings.confirmRequired
                    Layout.fillWidth: true
                    implicitHeight: confirmColumn.implicitHeight + 2 * Theme.spaceSm
                    radius: Theme.radiusSm
                    color: Theme.colorSurfaceSelected
                    border.width: 1
                    border.color: Theme.colorAccent

                    ColumnLayout {
                        id: confirmColumn
                        anchors.fill: parent
                        anchors.margins: Theme.spaceSm
                        spacing: Theme.spaceSm

                        Label {
                            Layout.fillWidth: true
                            text: modelSettings.confirmMessage
                            color: Theme.colorText
                            wrapMode: Text.Wrap
                        }

                        RowLayout {
                            Layout.fillWidth: true

                            Item { Layout.fillWidth: true }

                            HButton {
                                text: qsTr("Cancel")
                                onClicked: modelSettings.dismissExpensive()
                            }

                            HButton {
                                text: qsTr("Continue")
                                onClicked: modelSettings.confirmExpensive()
                            }
                        }
                    }
                }

                Item { Layout.preferredHeight: Theme.spaceLg }
            }
        }
    }
}
