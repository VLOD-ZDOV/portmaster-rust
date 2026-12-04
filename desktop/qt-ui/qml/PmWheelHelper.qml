import QtQuick

Item {
    id: helper
    property var flickable: (parent && parent.contentY !== undefined)
                            ? parent
                            : ((parent && parent.contentItem && parent.contentItem.contentY !== undefined) ? parent.contentItem : null)
    property real stepSize: 168.0
    property int animDuration: 100
    property real targetY: 0
    property bool animating: false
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
                helper.animating = false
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
        onFinished: helper.animating = false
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
            var isTouchpad = e.device && e.device.type === PointerDevice.TouchPad
            if (isTouchpad && e.pixelDelta && Math.abs(e.pixelDelta.y) > 0) {
                e.accepted = false
                return
            }
            e.accepted = true
            var originY = f.originY || 0
            var maxY = originY + Math.max(0, f.contentHeight - f.height)
            if (!helper.animating) helper.targetY = f.contentY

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
            var step = (e.angleDelta.y / 120.0) * -helper.stepSize * boost
            helper.targetY = Math.max(originY, Math.min(maxY, helper.targetY + step))
            wheelAnim.from = f.contentY
            wheelAnim.to = helper.targetY
            helper.animating = true
            wheelAnim.restart()
        }
    }
}
