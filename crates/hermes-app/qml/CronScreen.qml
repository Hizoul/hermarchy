// Card E2.2 cron screen: the CronJobs list half over the REST engine —
// rows built from the CronJobDisplayState port (state badge, run status,
// next run, humanized + raw schedule, the missed-fire cue), quick actions
// (pause/resume/trigger, delete ONLY through the confirm dialog) and the
// StateViews-style states. ALL state and logic live in the Cron bridge
// (AGENTS.md: QML is dumb); this file only binds properties and forwards
// commands.
//
// The `cron.changed` silent re-list is ENGINE-side (own ws → snapshot);
// this page adds no refresh mechanics beyond the retry/manual refresh op.
// The editor (create/update/blueprints) is E2.3's card — no add/edit
// affordance here (recorded delta: mobile's Add button + Edit icon +
// RunDetailsDialog stay unported; the row renders their fields inline).
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

import com.m57.rustyhermes 1.0

Item {
    id: root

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
    component RowAction: ToolButton {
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
            ToolButton {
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
            // The empty state's create action belongs to the editor (E2.3).
        }

        // ── the jobs list (wire order kept as-is — the gateway returns the
        // store's own order — mobile LazyColumn key = job.id parity) ──
        Flickable {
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
                    Button {
                        text: qsTr("Cancel")
                        activeFocusOnTab: true
                        onClicked: cron.cancelDelete()
                    }
                    Button {
                        text: qsTr("Delete")
                        activeFocusOnTab: true
                        onClicked: cron.confirmDelete()
                    }
                }
            }
        }
    }
}