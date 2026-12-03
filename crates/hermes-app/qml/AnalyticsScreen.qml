// Card E4.3 analytics screen: the day-range selector (7 / 30 / 90), the
// insights header (days / sessions / messages), the totals card with the
// E4.2 unit-normalised figures beside it, and the daily token + cost chart.
// ALL state and logic live in the Analytics bridge (AGENTS.md: QML is
// dumb); this file renders the bridge's `viewJson` and forwards commands.
// Every figure arrives pre-formatted by the engine ("—" when absent or
// guarded), so no number is formatted or rounded here.
//
// Keyboard: the Alt+1/2/3 registry actions reach this page through the
// shell's analyticsRangeRequested signal (Connections below); the chips are
// the mouse path to the same bridge call.
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

import click.mmb2.hermarchy 1.0

Item {
    id: root

    // The rendered view (serialised AnalyticsView). Re-parsed whenever the
    // bridge's viewJson changes.
    readonly property var v: JSON.parse(analytics.viewJson)
    readonly property var rows: v.daily || []

    // Chart series, bottom of the stack first. Colours are semantic tokens.
    readonly property var series: [
        { key: "input", label: "Input", color: Theme.colorAccent },
        { key: "output", label: "Output", color: Theme.colorInfo },
        { key: "cache_read", label: "Cache read", color: Theme.colorSuccess },
        { key: "reasoning", label: "Reasoning", color: Theme.colorWarning }
    ]

    function tokenTotal(r) {
        return r.input + r.output + r.cache_read + r.reasoning
    }
    readonly property real maxTokens: rows.reduce(function (m, r) {
        return Math.max(m, tokenTotal(r))
    }, 1)
    readonly property real maxCost: rows.reduce(function (m, r) {
        return Math.max(m, r.cost)
    }, 0)

    // Page (re)creation: attach to the SELECTED profile and revalidate the
    // selected window (mobile LaunchedEffect parity).
    Component.onCompleted: {
        analytics.activate("")
        analytics.selectWindow(analytics.days)
    }

    // Keyboard day selector: the shell runs the registry action and emits
    // the window; this page is the only consumer.
    Connections {
        target: shell
        function onAnalyticsRangeRequested(days) {
            analytics.selectWindow(days)
        }
        // E4.4 per-model table sort (Alt+S / Alt+D registry actions).
        function onAnalyticsSortNextRequested() {
            analytics.cycleModelSort()
        }
        function onAnalyticsSortDirectionRequested() {
            analytics.flipModelSortDirection()
        }
    }

    // One metric: label above value. Units are part of the label text.
    component Metric: Column {
        required property string label
        required property string value
        spacing: Theme.spaceXs
        width: 150

        Text {
            width: parent.width
            text: parent.label
            color: Theme.colorTextDim
            font.pixelSize: Theme.fontSmall
            wrapMode: Text.WordWrap
        }
        Text {
            text: parent.value
            color: Theme.colorText
            font.pixelSize: Theme.fontHeading
        }
    }

    // Section heading (mobile `SectionTitle` pattern).
    component SectionTitle: Text {
        color: Theme.colorText
        font.pixelSize: Theme.fontDefault
        font.bold: true
    }

    // One breakdown table row. `cells` are display strings; column 0 takes
    // the remaining width and elides, the rest are fixed-width and
    // right-aligned. `header` styles the column titles.
    component TableRow: RowLayout {
        required property var cells
        required property var widths
        property bool header: false
        spacing: Theme.spaceSm

        Repeater {
            model: cells
            delegate: Text {
                required property string modelData
                required property int index
                Layout.fillWidth: index === 0
                Layout.preferredWidth: index === 0 ? 0 : widths[index]
                text: modelData
                elide: Text.ElideRight
                horizontalAlignment: index === 0 ? Text.AlignLeft : Text.AlignRight
                color: header ? Theme.colorTextDim : Theme.colorText
                font.pixelSize: header ? Theme.fontSmall : Theme.fontDefault
            }
        }
    }

    // One day-window chip (mirrors the NavRail button shape).
    component DayChip: HButton {
        required property string value
        readonly property bool current: Number(value) === analytics.days
        highlighted: current
        text: value + "d"
        font.pixelSize: Theme.fontDefault
        activeFocusOnTab: true
        onClicked: analytics.selectWindow(Number(value))

        background: Rectangle {
            radius: Theme.radiusSm
            color: parent.highlighted ? Theme.colorSurfaceSelected
                                      : (parent.hovered ? Theme.colorSurfaceHover
                                                        : Theme.colorSurface)
            border.width: parent.activeFocus ? 1 : 0
            border.color: Theme.colorAccent
        }
        contentItem: Text {
            text: parent.text
            color: parent.highlighted ? Theme.colorText : Theme.colorTextDim
            font.pixelSize: Theme.fontDefault
            horizontalAlignment: Text.AlignHCenter
            verticalAlignment: Text.AlignVCenter
        }
    }

    HScrollView {
        id: smoothScroll1
        SmoothWheelHandler { flickable: smoothScroll1.contentItem }
        anchors.fill: parent
        contentWidth: availableWidth
        clip: true

        ColumnLayout {
            width: parent.width
            spacing: Theme.spaceMd

            // ── header: title, day selector, insights line ──
            ColumnLayout {
                Layout.fillWidth: true
                Layout.margins: Theme.spaceMd
                spacing: Theme.spaceSm

                RowLayout {
                    Layout.fillWidth: true
                    spacing: Theme.spaceSm

                    Text {
                        text: qsTr("Analytics")
                        color: Theme.colorText
                        font.pixelSize: Theme.fontHeading
                    }
                    Item { Layout.fillWidth: true }
                    Repeater {
                        model: analytics.dayOptions
                        delegate: DayChip {
                            required property string modelData
                            value: modelData
                        }
                    }
                }

                Text {
                    Layout.fillWidth: true
                    text: qsTr("Last %1 days · %2 sessions · %3 messages")
                        .arg(root.v.insights_days)
                        .arg(root.v.insights_sessions)
                        .arg(root.v.insights_messages)
                    color: Theme.colorTextDim
                    font.pixelSize: Theme.fontDefault
                }
                Text {
                    visible: root.v.insights_error !== ""
                    Layout.fillWidth: true
                    text: root.v.insights_error
                    color: Theme.colorError
                    font.pixelSize: Theme.fontSmall
                    wrapMode: Text.WordWrap
                }
            }

            // ── state line: loading / usage failure ──
            Text {
                Layout.fillWidth: true
                Layout.leftMargin: Theme.spaceMd
                visible: root.v.loading || root.v.error !== ""
                text: root.v.error !== "" ? root.v.error : qsTr("Loading analytics…")
                color: root.v.error !== "" ? Theme.colorError : Theme.colorTextDim
                font.pixelSize: Theme.fontDefault
                wrapMode: Text.WordWrap
            }

            // ── totals card ──
            Rectangle {
                Layout.fillWidth: true
                Layout.leftMargin: Theme.spaceMd
                Layout.rightMargin: Theme.spaceMd
                implicitHeight: totalsGrid.implicitHeight + 2 * Theme.spaceMd
                radius: Theme.radiusMd
                color: Theme.colorSurface
                border.width: 1
                border.color: Theme.colorBorder

                GridLayout {
                    id: totalsGrid
                    anchors.fill: parent
                    anchors.margins: Theme.spaceMd
                    columns: 4
                    rowSpacing: Theme.spaceMd
                    columnSpacing: Theme.spaceMd

                    Metric { label: qsTr("Input tokens"); value: root.v.total_input }
                    Metric { label: qsTr("Output tokens"); value: root.v.total_output }
                    Metric { label: qsTr("Cache-read tokens"); value: root.v.total_cache_read }
                    Metric { label: qsTr("Reasoning tokens"); value: root.v.total_reasoning }
                    Metric { label: qsTr("Sessions"); value: root.v.total_sessions }
                    Metric { label: qsTr("API calls"); value: root.v.total_api_calls }
                    Metric { label: qsTr("Estimated cost (server unit)"); value: root.v.total_estimated_cost }
                    Metric { label: qsTr("Actual cost (server unit)"); value: root.v.total_actual_cost }
                }
            }

            // ── unit-normalised figures, beside the totals ──
            Rectangle {
                Layout.fillWidth: true
                Layout.leftMargin: Theme.spaceMd
                Layout.rightMargin: Theme.spaceMd
                implicitHeight: normGrid.implicitHeight + 2 * Theme.spaceMd
                radius: Theme.radiusMd
                color: Theme.colorSurface
                border.width: 1
                border.color: Theme.colorBorder

                GridLayout {
                    id: normGrid
                    anchors.fill: parent
                    anchors.margins: Theme.spaceMd
                    columns: 4
                    rowSpacing: Theme.spaceMd
                    columnSpacing: Theme.spaceMd

                    Metric { label: qsTr("Cost per 1M input tokens"); value: root.v.cost_per_mtok_in }
                    Metric { label: qsTr("Cost per 1M output tokens"); value: root.v.cost_per_mtok_out }
                    Metric { label: qsTr("Tokens per session (in + out)"); value: root.v.tokens_per_session }
                    Metric { label: qsTr("Reasoning tokens per session"); value: root.v.reasoning_per_session }
                    Metric { label: qsTr("Cost per session"); value: root.v.cost_per_session }
                    Metric { label: qsTr("Cache hit share (% of input + cache)"); value: root.v.cache_hit_share }
                    Metric { label: qsTr("Actual ÷ estimated cost"); value: root.v.actual_vs_estimated }
                }
            }

            // ── daily chart: stacked token bars, then the cost bars ──
            Rectangle {
                Layout.fillWidth: true
                Layout.leftMargin: Theme.spaceMd
                Layout.rightMargin: Theme.spaceMd
                Layout.bottomMargin: Theme.spaceMd
                implicitHeight: chartCol.implicitHeight + 2 * Theme.spaceMd
                radius: Theme.radiusMd
                color: Theme.colorSurface
                border.width: 1
                border.color: Theme.colorBorder

                ColumnLayout {
                    id: chartCol
                    anchors.fill: parent
                    anchors.margins: Theme.spaceMd
                    spacing: Theme.spaceSm

                    // legend
                    Row {
                        spacing: Theme.spaceMd
                        Repeater {
                            model: root.series
                            delegate: Row {
                                required property var modelData
                                spacing: Theme.spaceXs
                                Rectangle {
                                    width: 10
                                    height: 10
                                    radius: 2
                                    color: modelData.color
                                    anchors.verticalCenter: parent.verticalCenter
                                }
                                Text {
                                    text: modelData.label
                                    color: Theme.colorTextDim
                                    font.pixelSize: Theme.fontSmall
                                }
                            }
                        }
                        Row {
                            spacing: Theme.spaceXs
                            Rectangle {
                                width: 10
                                height: 10
                                radius: 2
                                color: Theme.colorError
                                anchors.verticalCenter: parent.verticalCenter
                            }
                            Text {
                                text: qsTr("Estimated cost")
                                color: Theme.colorTextDim
                                font.pixelSize: Theme.fontSmall
                            }
                        }
                    }

                    Text {
                        visible: root.rows.length === 0
                        text: qsTr("No daily data in this window.")
                        color: Theme.colorTextDim
                        font.pixelSize: Theme.fontDefault
                    }

                    // tokens: one stacked column per day, x = day order.
                    // Segments stack input (bottom) → output → cache read →
                    // reasoning (top); k maps one token to pixels.
                    Row {
                        id: tokenChart
                        visible: root.rows.length > 0
                        Layout.fillWidth: true
                        height: 160
                        spacing: Theme.spaceXs
                        readonly property real k: root.maxTokens > 0 ? height / root.maxTokens : 0

                        Repeater {
                            model: root.rows
                            delegate: Item {
                                required property var modelData
                                width: Math.max(8, (tokenChart.width - (root.rows.length - 1) * Theme.spaceXs) / root.rows.length)
                                height: tokenChart.height

                                Rectangle {
                                    width: parent.width
                                    height: modelData.input * tokenChart.k
                                    y: parent.height - height
                                    color: root.series[0].color
                                }
                                Rectangle {
                                    width: parent.width
                                    height: modelData.output * tokenChart.k
                                    y: parent.height - (modelData.input + modelData.output) * tokenChart.k
                                    color: root.series[1].color
                                }
                                Rectangle {
                                    width: parent.width
                                    height: modelData.cache_read * tokenChart.k
                                    y: parent.height - (modelData.input + modelData.output + modelData.cache_read) * tokenChart.k
                                    color: root.series[2].color
                                }
                                Rectangle {
                                    width: parent.width
                                    height: modelData.reasoning * tokenChart.k
                                    y: parent.height - root.tokenTotal(modelData) * tokenChart.k
                                    color: root.series[3].color
                                }
                            }
                        }
                    }

                    Text {
                        visible: root.rows.length > 0
                        text: qsTr("Tokens per day (stacked)")
                        color: Theme.colorTextDim
                        font.pixelSize: Theme.fontSmall
                    }

                    // cost: one bar per day, scaled to the window's max
                    Row {
                        id: costChart
                        visible: root.rows.length > 0
                        Layout.fillWidth: true
                        height: 90
                        spacing: Theme.spaceXs

                        Repeater {
                            model: root.rows
                            delegate: Item {
                                required property var modelData
                                width: Math.max(8, (costChart.width - (root.rows.length - 1) * Theme.spaceXs) / root.rows.length)
                                height: costChart.height

                                Rectangle {
                                    anchors.bottom: parent.bottom
                                    width: parent.width
                                    height: root.maxCost > 0
                                            ? Math.round(parent.height * modelData.cost / root.maxCost)
                                            : 0
                                    color: Theme.colorError
                                }
                            }
                        }
                    }

                    Text {
                        visible: root.rows.length > 0
                        text: qsTr("Estimated cost per day (server unit)")
                        color: Theme.colorTextDim
                        font.pixelSize: Theme.fontSmall
                    }
                }
            }

            // ── per-model usage table (E4.4) ──
            Rectangle {
                Layout.fillWidth: true
                Layout.leftMargin: Theme.spaceMd
                Layout.rightMargin: Theme.spaceMd
                Layout.bottomMargin: Theme.spaceMd
                implicitHeight: modelsCol.implicitHeight + 2 * Theme.spaceMd
                radius: Theme.radiusMd
                color: Theme.colorSurface
                border.width: 1
                border.color: Theme.colorBorder

                ColumnLayout {
                    id: modelsCol
                    anchors.fill: parent
                    anchors.margins: Theme.spaceMd
                    spacing: Theme.spaceSm

                    Text {
                        text: qsTr("Per-model usage")
                        color: Theme.colorText
                        font.pixelSize: Theme.fontDefault
                    }
                    AnalyticsModelsTable {
                        Layout.fillWidth: true
                        table: root.v.models
                    }
                }
            }

            // ── tools + skills breakdown (E4.5) ──
            // Shares and counts are the server's values, rendered as copy by
            // the bridge. Empty states need a loaded usage response; before
            // it lands only the state line above speaks.
            Rectangle {
                Layout.fillWidth: true
                Layout.leftMargin: Theme.spaceMd
                Layout.rightMargin: Theme.spaceMd
                Layout.bottomMargin: Theme.spaceMd
                implicitHeight: breakdownCol.implicitHeight + 2 * Theme.spaceMd
                radius: Theme.radiusMd
                color: Theme.colorSurface
                border.width: 1
                border.color: Theme.colorBorder

                ColumnLayout {
                    id: breakdownCol
                    anchors.fill: parent
                    anchors.margins: Theme.spaceMd
                    spacing: Theme.spaceMd

                    // ── top tools ──
                    SectionTitle { text: qsTr("Top tools") }

                    TableRow {
                        visible: root.v.usage_loaded && root.v.tools.length > 0
                        Layout.fillWidth: true
                        header: true
                        widths: [0, 90, 110]
                        cells: [qsTr("Tool"), qsTr("Calls"), qsTr("Share")]
                    }
                    Repeater {
                        model: root.v.usage_loaded ? root.v.tools : []
                        delegate: TableRow {
                            required property var modelData
                            Layout.fillWidth: true
                            widths: [0, 90, 110]
                            cells: [modelData.tool, modelData.count, modelData.share]
                        }
                    }
                    Text {
                        visible: root.v.usage_loaded && root.v.tools.length === 0
                        text: qsTr("No tool calls in this window.")
                        color: Theme.colorTextDim
                        font.pixelSize: Theme.fontDefault
                    }

                    // ── skill summary ──
                    SectionTitle { text: qsTr("Skills") }

                    GridLayout {
                        Layout.fillWidth: true
                        columns: 4
                        rowSpacing: Theme.spaceMd
                        columnSpacing: Theme.spaceMd

                        Metric { label: qsTr("Skill loads"); value: root.v.skill_loads }
                        Metric { label: qsTr("Skill edits"); value: root.v.skill_edits }
                        Metric { label: qsTr("Skill actions"); value: root.v.skill_actions }
                        Metric { label: qsTr("Distinct skills used"); value: root.v.distinct_skills }
                    }

                    // ── top skills: view / manage / total, share, last used ──
                    SectionTitle { text: qsTr("Top skills") }

                    TableRow {
                        visible: root.v.usage_loaded && root.v.top_skills.length > 0
                        Layout.fillWidth: true
                        header: true
                        widths: [0, 70, 70, 80, 90, 170]
                        cells: [qsTr("Skill"), qsTr("Total"), qsTr("Views"), qsTr("Manages"),
                                qsTr("Share"), qsTr("Last used")]
                    }
                    Repeater {
                        model: root.v.usage_loaded ? root.v.top_skills : []
                        delegate: TableRow {
                            required property var modelData
                            Layout.fillWidth: true
                            widths: [0, 70, 70, 80, 90, 170]
                            cells: [modelData.skill, modelData.total, modelData.views,
                                    modelData.manages, modelData.share, modelData.last_used]
                        }
                    }
                    Text {
                        visible: root.v.usage_loaded && root.v.top_skills.length === 0
                        text: qsTr("No skill activity in this window.")
                        color: Theme.colorTextDim
                        font.pixelSize: Theme.fontDefault
                    }
                }
            }
        }
    }
}
