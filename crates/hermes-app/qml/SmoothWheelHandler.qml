import QtQuick

WheelHandler {
    id: root

    required property Flickable flickable
    property real notchPixels: 100
    property real maxAccelerationFactor: 4
    property int accelerationWindowMs: 120
    property real targetY: 0
    property real accelerationFactor: 1
    property real lastNotchMs: 0

    property real touchpadGain: 2.5
    property real flingFriction: 0.002
    property real flingMinVelocity: 0.5
    property real flingStoppedVelocity: 0.01
    property int velocityRelevanceMs: 100
    property int maxVelocitySamples: 5
    property int minVelocitySampleMs: 5
    property var velocitySamples: []
    property real sampleAccumPx: 0
    property real sampleStartMs: 0
    property real lastFingerMs: 0
    property real flingV0: 0
    property real flingStartY: 0
    property real flingElapsedMs: 0
    property real flingLastMs: 0

    readonly property real minContentY: flickable.originY
    readonly property real maxContentY: flickable.originY
        + Math.max(0, flickable.contentHeight - flickable.height)

    acceptedDevices: PointerDevice.Mouse | PointerDevice.TouchPad
    acceptedModifiers: Qt.NoModifier

    function clampContentY(y) {
        return Math.max(minContentY, Math.min(maxContentY, y))
    }

    function scrollBy(pixels) {
        fling.stop()
        const base = glide.running ? root.targetY : flickable.contentY
        root.targetY = clampContentY(base + pixels)
        glide.stop()
        glide.from = flickable.contentY
        glide.to = root.targetY
        glide.start()
    }

    function scrollDirectly(pixels) {
        glide.stop()
        fling.stop()
        flickable.contentY = clampContentY(flickable.contentY + pixels)
        root.targetY = flickable.contentY
    }

    function trackFinger(pixels) {
        const now = Date.now()
        if (now - lastFingerMs > velocityRelevanceMs) {
            velocitySamples = []
            sampleAccumPx = 0
            sampleStartMs = now
        }
        lastFingerMs = now
        sampleAccumPx += pixels
        const dt = now - sampleStartMs
        if (dt < minVelocitySampleMs)
            return
        let samples = velocitySamples.concat([{ t: now, v: sampleAccumPx / dt }])
        if (samples.length > maxVelocitySamples)
            samples = samples.slice(samples.length - maxVelocitySamples)
        velocitySamples = samples
        sampleAccumPx = 0
        sampleStartMs = now
    }

    function fingerVelocity(now) {
        let sum = 0
        let count = 0
        for (const s of velocitySamples) {
            if (now - s.t < velocityRelevanceMs) {
                sum += s.v
                count++
            }
        }
        return count > 0 ? sum / count : 0
    }

    function scrollTouchpad(pixels) {
        trackFinger(pixels)
        scrollDirectly(pixels * touchpadGain)
    }

    function startFling() {
        const now = Date.now()
        const v = fingerVelocity(now)
        velocitySamples = []
        if (Math.abs(v) <= flingMinVelocity)
            return
        glide.stop()
        flingV0 = v * touchpadGain
        flingStartY = flickable.contentY
        flingElapsedMs = 0
        flingLastMs = now
        fling.start()
    }

    function stepFling() {
        const now = Date.now()
        flingElapsedMs += now - flingLastMs
        flingLastMs = now
        const keep = 1 - flingFriction
        const decay = Math.pow(keep, flingElapsedMs)
        const v = flingV0 * decay
        const target = flingStartY + flingV0 * (1 - decay) / -Math.log(keep)
        const y = clampContentY(target)
        flickable.contentY = y
        root.targetY = y
        if (Math.abs(v) < flingStoppedVelocity || y !== target)
            fling.stop()
    }

    onWheel: function(event) {
        // A pure horizontal swipe carries no vertical delta: leave it to the
        // view's own horizontal handling instead of swallowing it here.
        if (event.pixelDelta.y === 0 && event.angleDelta.y === 0) {
            event.accepted = false
            return
        }
        const wheelDy = event.pixelDelta.y !== 0 ? -event.pixelDelta.y : -event.angleDelta.y
        const atEnd = (wheelDy > 0 && flickable.contentY >= maxContentY - 0.5)
                   || (wheelDy < 0 && flickable.contentY <= minContentY + 0.5)
        const angle = event.angleDelta.y
        const mouseNotch = angle !== 0 && angle % 120 === 0
        if (!mouseNotch && event.pixelDelta.y !== 0) {
            scrollTouchpad(-event.pixelDelta.y)
        } else if (angle !== 0) {
            const now = Date.now()
            if (now - lastNotchMs < accelerationWindowMs)
                accelerationFactor = Math.min(maxAccelerationFactor, accelerationFactor * 1.5)
            else
                accelerationFactor = 1
            lastNotchMs = now
            scrollBy(-(angle / 120) * notchPixels * accelerationFactor)
        }
        if (event.phase === 3)
            startFling()
        event.accepted = !atEnd
    }

    property NumberAnimation glide: NumberAnimation {
        target: root.flickable
        property: "contentY"
        duration: 160
        easing.type: Easing.OutCubic
    }

    property Timer fling: Timer {
        interval: 16
        repeat: true
        onTriggered: root.stepFling()
    }

    property Connections movementWatch: Connections {
        target: root.flickable
        function onMovementStarted() {
            root.glide.stop()
            root.fling.stop()
        }
    }
}
