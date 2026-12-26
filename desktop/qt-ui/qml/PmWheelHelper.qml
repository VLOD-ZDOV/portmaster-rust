import QtQuick

Item {
    id: helper
    z: 100
    property var flickable: (parent && parent.contentY !== undefined)
                            ? parent
                            : ((parent && parent.contentItem && parent.contentItem.contentY !== undefined)
                               ? parent.contentItem
                               : ((parent && parent.parent && parent.parent.contentY !== undefined) ? parent.parent : null))
    property real stepSize: 185.0
    property int animDuration: 110
    property real targetY: 0
    property real lastWheelMs: 0
    property int lastDir: 0
    property real streak: 0
    anchors.fill: parent

    Connections {
        target: helper.flickable
        ignoreUnknownSignals: true
        function onDraggingChanged() {
            if (helper.flickable && helper.flickable.dragging) {
                wheelAnim.stop()
                helper.targetY = helper.flickable.contentY
            }
        }
    }

    NumberAnimation {
        id: wheelAnim
        target: helper.flickable
        property: "contentY"
        duration: helper.animDuration
        easing.type: Easing.OutQuint
    }

    WheelHandler {
        target: null
        blocking: false
        acceptedDevices: PointerDevice.AllDevices
        orientation: Qt.Vertical
        onWheel: function(e) {
            var f = helper.flickable
            if (!f || f.contentHeight <= f.height) {
                e.accepted = false
                return
            }

            var originY = f.originY || 0
            var maxY = originY + Math.max(0, f.contentHeight - f.height)
            var isTouchpad = !!(e.device && e.device.type === PointerDevice.TouchPad)
            var hasPixel = !!(e.pixelDelta && Math.abs(e.pixelDelta.y) > 0)
            var hasAngle = !!(e.angleDelta && Math.abs(e.angleDelta.y) > 0)

            // Precision touchpad / Wayland pixel-delta scrolling: apply 1:1 directly without blocking fallback.
            if ((isTouchpad && hasPixel) || (!hasAngle && hasPixel)) {
                wheelAnim.stop()
                if (f.cancelFlick) f.cancelFlick()
                var directY = Math.max(originY, Math.min(maxY, f.contentY - e.pixelDelta.y))
                if (Math.abs(directY - f.contentY) < 0.25) {
                    e.accepted = false
                    return
                }
                f.contentY = directY
                helper.targetY = directY
                e.accepted = true
                return
            }

            if (!hasAngle) {
                e.accepted = false
                return
            }

            var dir = e.angleDelta.y > 0 ? -1 : 1
            var nowMs = Date.now()
            var dt = nowMs - helper.lastWheelMs
            if (dt < 180 && dir === helper.lastDir) {
                // Rapid consecutive notches ramp acceleration smoothly up to 5x.
                var ramp = dt < 65 ? 1.5 : (dt < 120 ? 1.0 : 0.6)
                helper.streak = Math.min(10.0, helper.streak + ramp)
            } else {
                helper.streak = 0
            }
            helper.lastWheelMs = nowMs
            helper.lastDir = dir

            var modBoost = (e.modifiers & Qt.ShiftModifier) ? 3.0 : 1.0
            var boost = (1.0 + helper.streak * 0.4) * modBoost
            var step = (e.angleDelta.y / 120.0) * -helper.stepSize * boost
            var baseY = wheelAnim.running ? helper.targetY : f.contentY
            var nextY = Math.max(originY, Math.min(maxY, baseY + step))
            if (Math.abs(nextY - f.contentY) < 0.5) {
                e.accepted = false
                return
            }
            e.accepted = true
            if (f.cancelFlick) f.cancelFlick()
            helper.targetY = nextY
            // Shorter duration during fast streaks keeps high-Hz scrolling snappy.
            wheelAnim.duration = Math.round(Math.max(70, helper.animDuration - helper.streak * 3.5))
            wheelAnim.from = f.contentY
            wheelAnim.to = nextY
            wheelAnim.restart()
        }
    }
}
