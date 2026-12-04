// Card E4.4 per-model usage table. Rust owns the rows, the cell copy, the
// fallback choice and the sort (analytics_models.rs); this component renders
// `table` (the `models` object of the analytics viewJson) and forwards a
// header click to the bridge. Cells arrive formatted ("—" when absent), so no
// number is formatted or sorted here.
//
// Keyboard: Tab reaches the header buttons (Enter / Space sorts by that
// column); the rows are a ListView (Up / Down / Home / End move the
// highlight). Alt+S and Alt+D are registry actions routed by the page.
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

import click.mmb2.hermarchy 1.0

Item {
    id: root

    // The `models` object of the rendered view (see analytics_models.rs).
    required property var table

    // Column copy, keyed by the engine's column ids. The order and the set of
    // columns come from the engine (table.columns).
    readonly property var labels: ({
        model: qsTr("Model"),
        provider: qsTr("Provider"),
        input_tokens: qsTr("Input tokens"),
        output_tokens: qsTr("Output tokens"),
        cache_read: qsTr("Cache-read tokens"),
        reasoning: qsTr("Reasoning tokens"),
        estimated_cost: qsTr("Est. cost"),
        actual_cost: qsTr("Actual cost"),
        sessions: qsTr("Sessions"),
        api_calls: qsTr("API calls"),
        avg_tokens_per_session: qsTr("Avg tokens / session"),
        last_used: qsTr("Last used"),
        cost_per_mtok_in: qsTr("Cost / 1M in"),
        cost_per_mtok_out: qsTr("Cost / 1M out"),
        cost_per_session: qsTr("Cost / session"),
        cost_per_api_call: qsTr("Cost / API call"),
        cache_hit_share: qsTr("Cache-hit share")
    })

    readonly property var stateLines: ({
        loading: qsTr("Loading per-model usage…"),
        empty: qsTr("No model usage in this window."),
        error: qsTr("Per-model usage could not be loaded.")
    })

    readonly property var cols: table.columns || []
    readonly property int rowHeight: 28

    function widthOf(id) {
        if (id === "model")
            return 200
        if (id === "provider")
            return 140
        if (id === "last_used")
            return 170
        return 120
    }
    function isText(id) {
        return id === "model" || id === "provider"
    }
    function headerText(index) {
        const id = cols[index]
        const base = labels[id] || id
        if (id !== table.sort_column)
            return base
        return base + (table.sort_desc ? "  ▼" : "  ▲")
    }
    readonly property real tableWidth: cols.reduce(function (w, id) {
        return w + widthOf(id)
    }, 0)

    implicitHeight: content.implicitHeight

    ColumnLayout {
        id: content
        width: root.width
        spacing: Theme.spaceSm

        Text {
            Layout.fillWidth: true
            visible: root.table.state !== "ready"
            text: root.table.state === "error" ? root.table.error
                  : (root.stateLines[root.table.state] || "")
            color: root.table.state === "error" ? Theme.colorError : Theme.colorTextDim
            font.pixelSize: Theme.fontDefault
            wrapMode: Text.WordWrap
        }
        Text {
            Layout.fillWidth: true
            visible: root.table.state === "ready" && root.table.error !== ""
            text: root.table.error
            color: Theme.colorError
            font.pixelSize: Theme.fontSmall
            wrapMode: Text.WordWrap
        }
        Text {
            Layout.fillWidth: true
            visible: root.table.notice !== ""
            text: root.table.notice
            color: Theme.colorTextDim
            font.pixelSize: Theme.fontSmall
            wrapMode: Text.WordWrap
        }

        Flickable {
            id: scroller
            Layout.fillWidth: true
            visible: root.table.state === "ready"
            implicitHeight: body.implicitHeight
            clip: true
            contentWidth: root.tableWidth
            contentHeight: body.implicitHeight
            flickableDirection: Flickable.HorizontalFlick
            boundsBehavior: Flickable.StopAtBounds

            ColumnLayout {
                id: body
                width: root.tableWidth
                spacing: 0

                // ── header: one button per column; Enter / Space sorts ──
                Row {
                    id: header
                    spacing: 0
                    Repeater {
                        model: root.cols
                        delegate: HButton {
                            required property string modelData
                            required property int index
                            width: root.widthOf(modelData)
                            height: root.rowHeight
                            activeFocusOnTab: true
                            flat: true
                            text: root.headerText(index)
                            font.pixelSize: Theme.fontSmall
                            onClicked: analytics.sortModelsBy(index)

                            background: Rectangle {
                                color: parent.activeFocus ? Theme.colorSurfaceHover
                                                          : Theme.colorSurface
                                border.width: parent.activeFocus ? 1 : 0
                                border.color: Theme.colorAccent
                            }
                            contentItem: Text {
                                text: parent.text
                                color: modelData === root.table.sort_column
                                       ? Theme.colorText : Theme.colorTextDim
                                font.pixelSize: Theme.fontSmall
                                font.bold: modelData === root.table.sort_column
                                elide: Text.ElideRight
                                horizontalAlignment: root.isText(modelData)
                                                     ? Text.AlignLeft : Text.AlignRight
                                verticalAlignment: Text.AlignVCenter
                                leftPadding: Theme.spaceXs
                                rightPadding: Theme.spaceXs
                            }
                        }
                    }
                }

                // ── rows: keyboard-navigable; Up / Down / Home / End ──
                ListView {
                    SmoothWheelHandler { flickable: list }
                    id: list
                    width: root.tableWidth
                    height: Math.min(count * root.rowHeight, 360)
                    implicitHeight: height
                    clip: true
                    focus: true
                    activeFocusOnTab: true
                    keyNavigationEnabled: true
                    highlightFollowsCurrentItem: true
                    model: root.table.rows
                    currentIndex: 0
                    boundsBehavior: Flickable.StopAtBounds

                    highlight: Rectangle {
                        color: Theme.colorSurfaceSelected
                        border.width: list.activeFocus ? 1 : 0
                        border.color: Theme.colorAccent
                    }

                    delegate: Item {
                        required property var modelData
                        required property int index
                        width: root.tableWidth
                        height: root.rowHeight

                        Row {
                            anchors.verticalCenter: parent.verticalCenter
                            Repeater {
                                model: root.cols
                                delegate: Text {
                                    required property string modelData
                                    required property int index
                                    width: root.widthOf(modelData)
                                    text: parent.parent.modelData[index]
                                    color: Theme.colorText
                                    font.pixelSize: Theme.fontDefault
                                    elide: Text.ElideRight
                                    leftPadding: Theme.spaceXs
                                    rightPadding: Theme.spaceXs
                                    horizontalAlignment: root.isText(modelData)
                                                         ? Text.AlignLeft : Text.AlignRight
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
