// Themed single-choice row (mobile parity with ExpressiveChoiceRow, origin/main
// app/src/main/java/com/m57/hermescontrol/ui/common/ExpressiveChoiceRow.kt).
// One HButton per option, every label on ONE line (no wrap, no elide), and the
// row scrolls sideways when the options do not fit. Nothing is hidden behind an
// overflow affordance.
//
// Single-choice (default): `picked(index, text)` fires only on a change: a click
// on the selected option does nothing. `selectedIndex` -1 means no option is
// selected (an answer button row), so every click picks.
//
// Multi-select (`multi: true`, card t_a80f1d9b): each chip is a toggle. The chips
// whose label is in `selectedTexts` are filled. `picked(index, text)` fires on
// EVERY click, because the caller flips that chip's membership. Space on a chip
// goes to `spaceToggled(index, event)`; the caller sets `event.accepted` when it
// consumed the key, which stops the chip's own click.
//
// Built on HScrollView, not a bare Flickable: the ScrollBar.horizontal attached
// property only exists on ScrollView, so a Flickable here fails to load.
import QtQuick

import click.mmb2.hermarchy 1.0

HScrollView {
    SmoothWheelHandler { flickable: row.contentItem }
    id: row

    // The option labels, in order.
    property var labels: []
    // The highlighted (selected) option, or -1.
    property int selectedIndex: -1
    // The accent-filled option, or -1. Single-choice only.
    property int primaryIndex: -1
    // Multi-select mode: each chip toggles; `selectedTexts` lists the chips on.
    property bool multi: false
    property var selectedTexts: []
    // Whether Tab lands on the chips. A multi-select row sits inside its
    // section's own focus order, so it turns this off.
    property bool tabStops: true
    // Answer prompts: a click always picks (even on `selectedIndex`), and
    // Enter/Space never answer straight from focus. The first Enter/Space on
    // a focused option emits `keySelected` (the caller arms it, drawn with the
    // selected fill); Enter/Space on the armed option emits `picked`.
    property bool armOnKey: false
    property bool alwaysPick: false

    readonly property int count: labels.length

    signal picked(int index, string text)
    signal keySelected(int index)
    signal spaceToggled(int index, var event)

    function isOn(index) {
        return row.multi && row.selectedTexts.indexOf(row.labels[index]) !== -1
    }

    function isActivateKey(key) {
        return key === Qt.Key_Return || key === Qt.Key_Enter || key === Qt.Key_Space
    }

    // The option button at `index`, or null when it is not built yet.
    function itemAt(index) {
        return repeater.itemAt(index)
    }

    // Focus follows Tab: keep the focused option inside the viewport.
    function scrollTo(itemX, itemWidth) {
        const flick = row.contentItem
        if (itemX < flick.contentX)
            flick.contentX = itemX
        else if (itemX + itemWidth > flick.contentX + flick.width)
            flick.contentX = itemX + itemWidth - flick.width
    }

    // Focus the first option. False when the row has no option.
    function focusFirst() {
        const first = repeater.itemAt(0)
        if (!first)
            return false
        first.forceActiveFocus()
        return true
    }

    implicitWidth: choices.implicitWidth
    implicitHeight: choices.implicitHeight
    clip: true

    Row {
        id: choices
        spacing: Theme.spaceSm

        Repeater {
            id: repeater
            model: row.count

            delegate: HButton {
                required property int index
                text: row.labels[index]
                primary: row.multi ? row.isOn(index) : index === row.primaryIndex
                highlighted: !row.multi && index === row.selectedIndex
                activeFocusOnTab: row.tabStops
                onClicked: {
                    if (row.multi || row.alwaysPick || index !== row.selectedIndex)
                        row.picked(index, text)
                }
                onActiveFocusChanged: {
                    if (activeFocus)
                        row.scrollTo(x, width)
                }
                // Space toggles a multi-select chip; the caller accepts the key
                // when it consumed it, so the button's own click does not fire.
                // An answer row takes Enter/Space itself (armOnKey), so the
                // button's built-in key-to-click never answers from focus.
                Keys.priority: Keys.BeforeItem
                Keys.onPressed: (event) => {
                    if (row.multi && event.key === Qt.Key_Space) {
                        row.spaceToggled(index, event)
                    } else if (row.armOnKey && row.isActivateKey(event.key)) {
                        event.accepted = true
                        if (index === row.selectedIndex)
                            row.picked(index, text)
                        else
                            row.keySelected(index)
                    }
                }
                Keys.onReleased: (event) => {
                    if (row.armOnKey && row.isActivateKey(event.key))
                        event.accepted = true
                }
            }
        }
    }
}
