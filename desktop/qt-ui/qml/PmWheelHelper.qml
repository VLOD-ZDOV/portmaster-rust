import QtQuick

Item {
    id: helper
    z: 100
    property var flickable: (parent && parent.contentY !== undefined)
                            ? parent
                            : ((parent && parent.contentItem && parent.contentItem.contentY !== undefined)
                               ? parent.contentItem
                               : ((parent && parent.parent && parent.parent.contentY !== undefined) ? parent.parent : null))
    property real stepSize: 168.0
    property int animDuration: 100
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
        easing.type: Easing.OutCubic
    }

    WheelHandler {
        target: null
        acceptedDevices: PointerDevice.Mouse | PointerDevice.TouchPad
        onWheel: function(e) {
            var f = helper.flickable
            if (!f || f.contentHeight <= f.height) {
                e.accepted = false
                return
            }
            var isTouchpad = !!(e.device && e.device.type === PointerDevice.TouchPad)
            if (isTouchpad && e.pixelDelta && Math.abs(e.pixelDelta.y) > 0) {
                e.accepted = false
                return
            }

            var step = 0
            if (e.angleDelta && Math.abs(e.angleDelta.y) > 0) {
                var dir = e.angleDelta.y > 0 ? -1 : 1
                var nowMs = Date.now()
                if (nowMs - helper.lastWheelMs < 140 && dir === helper.lastDir) {
                    helper.streak = Math.min(4, helper.streak + 1)
                } else {
                    helper.streak = 0
                }
                helper.lastWheelMs = nowMs
                helper.lastDir = dir

                var boost = 1.0 + helper.streak * 0.30
                step = (e.angleDelta.y / 120.0) * -helper.stepSize * boost
            } else if (e.pixelDelta && Math.abs(e.pixelDelta.y) > 0) {
                step = -e.pixelDelta.y * 2.5
            } else {
                e.accepted = false
                return
            }

            var originY = f.originY || 0
            var maxY = originY + Math.max(0, f.contentHeight - f.height)
            var baseY = wheelAnim.running ? helper.targetY : f.contentY
            var nextY = Math.max(originY, Math.min(maxY, baseY + step))
            if (Math.abs(nextY - f.contentY) < 0.5) {
                e.accepted = false
                return
            }
            e.accepted = true
            if (f.cancelFlick) f.cancelFlick()
            helper.targetY = nextY
            wheelAnim.from = f.contentY
            wheelAnim.to = nextY
            wheelAnim.restart()
        }
    }
}
