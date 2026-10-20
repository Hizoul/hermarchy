// Mouse-wheel scrolling for the kanban surfaces (card Q3). Those surfaces
// are NOT drag-scrollable (Flickable.interactive is false): a drag over
// text only selects it, and the wheel plus the scrollbars do the scrolling.
// Shift+wheel maps to the horizontal axis. A surface already at its end
// passes the wheel on to the parent surface.
import QtQuick

WheelHandler {
    id: wheel

    required property var flick

    target: wheel.flick
    acceptedDevices: PointerDevice.Mouse | PointerDevice.TouchPad

    onWheel: (event) => {
        var dy = event.angleDelta.y
        var dx = event.angleDelta.x
        if (event.modifiers & Qt.ShiftModifier) {
            dx = dy
            dy = 0
        }
        var maxX = Math.max(0, wheel.flick.contentWidth - wheel.flick.width)
        var maxY = Math.max(0, wheel.flick.contentHeight - wheel.flick.height)
        var nx = Math.max(0, Math.min(maxX, wheel.flick.contentX - dx / 120 * 48))
        var ny = Math.max(0, Math.min(maxY, wheel.flick.contentY - dy / 120 * 48))
        var moved = nx !== wheel.flick.contentX || ny !== wheel.flick.contentY
        wheel.flick.contentX = nx
        wheel.flick.contentY = ny
        event.accepted = moved
    }
}
