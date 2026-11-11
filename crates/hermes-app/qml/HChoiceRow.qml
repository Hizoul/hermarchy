// Themed single-choice row (mobile parity with ExpressiveChoiceRow, origin/main
// app/src/main/java/com/m57/hermescontrol/ui/common/ExpressiveChoiceRow.kt).
// One HButton per option, every label on ONE line (no wrap, no elide), and the
// row scrolls sideways when the options do not fit. Nothing is hidden behind an
// overflow affordance. `picked(index, text)` fires only on a change: a click on
// the selected option does nothing. `selectedIndex` -1 means no option is
// selected (an answer button row), so every click picks.
//
// Built on HScrollView, not a bare Flickable: the ScrollBar.horizontal attached
// property only exists on ScrollView, so a Flickable here fails to load.
import QtQuick

import com.m57.rustyhermes 1.0

HScrollView {
    id: row

    // The option labels, in order.
    property var labels: []
    // The highlighted (selected) option, or -1.
    property int selectedIndex: -1
    // The accent-filled option, or -1.
    property int primaryIndex: -1

    readonly property int count: labels.length

    signal picked(int index, string text)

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
                primary: index === row.primaryIndex
                highlighted: index === row.selectedIndex
                activeFocusOnTab: true
                onClicked: {
                    if (index !== row.selectedIndex)
                        row.picked(index, text)
                }
                onActiveFocusChanged: {
                    if (activeFocus)
                        row.scrollTo(x, width)
                }
            }
        }
    }
}
