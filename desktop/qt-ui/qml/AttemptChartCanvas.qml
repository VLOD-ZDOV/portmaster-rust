import QtQuick
import QtQuick.Controls

// Dual-layer timeline comparing intercepted/aborted attempts vs real traffic.
Item {
    id: root
    property var buckets: []
    property bool bytesMode: false
    property int hoverIdx: -1

    function fmtBytes(b) {
        var v = Number(b) || 0
        if (v < 1024) return Math.round(v) + " B"
        if (v < 1024 * 1024) return (v / 1024).toFixed(1) + " KB"
        if (v < 1024 * 1024 * 1024) return (v / (1024 * 1024)).toFixed(2) + " MB"
        return (v / (1024 * 1024 * 1024)).toFixed(2) + " GB"
    }

    function fmtTime(ts) {
        if (!ts) return "--:--"
        var d = new Date(Number(ts) * 1000)
        var hh = ("0" + d.getHours()).slice(-2)
        var mm = ("0" + d.getMinutes()).slice(-2)
        var ss = ("0" + d.getSeconds()).slice(-2)
        return hh + ":" + mm + ":" + ss
    }

    onBucketsChanged: canvas.requestPaint()
    onBytesModeChanged: canvas.requestPaint()
    onHoverIdxChanged: canvas.requestPaint()

    Canvas {
        id: canvas
        anchors.fill: parent
        onWidthChanged: if (width > 0 && height > 0) requestPaint()
        onHeightChanged: if (width > 0 && height > 0) requestPaint()

        onPaint: {
            var ctx = getContext("2d")
            ctx.clearRect(0, 0, width, height)
            var list = root.buckets || []
            var n = list.length
            if (n === 0 || width < 40 || height < 30) return

            var padL = 46
            var padR = 8
            var padT = 10
            var padB = 20
            var pw = Math.max(1, width - padL - padR)
            var ph = Math.max(1, height - padT - padB)

            // Compute max scale.
            var maxVal = 1
            for (var i = 0; i < n; i++) {
                var b = list[i] || {}
                var v = 0
                if (root.bytesMode) {
                    var realB = (Number(b.allowedRxBytes) || 0) + (Number(b.allowedTxBytes) || 0)
                    var blkB = Number(b.blockedBytes) || 0
                    v = Math.max(realB, blkB)
                } else {
                    var okA = Number(b.allowedAttempts) || 0
                    var blkA = Number(b.blockedAttempts) || 0
                    v = Math.max(okA, blkA)
                }
                if (v > maxVal) maxVal = v
            }

            // Grid lines + Y-axis labels.
            ctx.strokeStyle = "#24262f"
            ctx.lineWidth = 1
            ctx.fillStyle = "#6e7280"
            ctx.font = "10px monospace"
            ctx.textAlign = "right"
            for (var g = 0; g <= 2; g++) {
                var y = padT + ph * (g / 2.0)
                ctx.beginPath()
                ctx.moveTo(padL, y)
                ctx.lineTo(padL + pw, y)
                ctx.stroke()
                var valAt = maxVal * (1.0 - g / 2.0)
                var lbl = root.bytesMode ? root.fmtBytes(valAt) : Math.round(valAt).toString()
                ctx.fillText(lbl, padL - 6, y + 3)
            }

            var step = pw / n
            var barW = Math.max(3, Math.floor(step * 0.72))

            for (var j = 0; j < n; j++) {
                var item = list[j] || {}
                var x = padL + j * step + (step - barW) * 0.5

                if (j === root.hoverIdx) {
                    ctx.fillStyle = "rgba(78, 151, 250, 0.12)"
                    ctx.fillRect(padL + j * step, padT, step, ph)
                }

                if (root.bytesMode) {
                    var rx = Number(item.allowedRxBytes) || 0
                    var tx = Number(item.allowedTxBytes) || 0
                    var realTot = rx + tx
                    var blkBytes = Number(item.blockedBytes) || 0
                    var halfW = Math.max(2, Math.floor((barW - 1) / 2))

                    if (realTot > 0) {
                        var hReal = Math.max(2, (realTot / maxVal) * ph)
                        ctx.fillStyle = "rgba(78, 151, 250, 0.75)"
                        ctx.fillRect(x, padT + ph - hReal, halfW, hReal)
                    }
                    if (blkBytes > 0) {
                        var hBlk = Math.max(2, (blkBytes / maxVal) * ph)
                        ctx.fillStyle = "#f03c3c"
                        ctx.fillRect(x + halfW + 1, padT + ph - hBlk, halfW, hBlk)
                    }
                } else {
                    var okCnt = Number(item.allowedAttempts) || 0
                    var kAb = Number(item.kernelAborts) || 0
                    var synB = Number(item.handshakeBlocked) || 0
                    var udpB = Number(item.udpBlocked) || 0
                    var insB = Number(item.inspectBlocked) || 0
                    var dnsB = Number(item.dnsBlocked) || 0
                    var totBlk = Number(item.blockedAttempts) || 0
                    var otherBlk = Math.max(0, totBlk - (kAb + synB + udpB + insB + dnsB))
                    var halfW = Math.max(2, Math.floor((barW - 1) / 2))

                    // Left bar: actually allowed external/LAN attempts.
                    if (okCnt > 0) {
                        var hOk = Math.max(2, (okCnt / maxVal) * ph)
                        ctx.fillStyle = "#1de966"
                        ctx.fillRect(x, padT + ph - hOk, halfW, hOk)
                    }

                    // Right stacked bar: blocked attempts by interception stage.
                    var curY = padT + ph
                    var segs = [
                        { v: kAb,               c: "#e01d1d" }, // Aborted in kernel before handshake
                        { v: synB + otherBlk,   c: "#f97316" }, // Stopped on connection start (SYN)
                        { v: udpB + insB,       c: "#f59e0b" }, // UDP / DPI inspect
                        { v: dnsB,              c: "#a78bfa" }  // Blocked at DNS
                    ]
                    for (var s = 0; s < segs.length; s++) {
                        if (segs[s].v <= 0) continue
                        var sh = Math.max(2, (segs[s].v / maxVal) * ph)
                        curY -= sh
                        if (curY < padT) { sh -= (padT - curY); curY = padT }
                        ctx.fillStyle = segs[s].c
                        ctx.fillRect(x + halfW + 1, curY, halfW, sh)
                    }
                }
            }

            // X-axis timestamps (first, mid, last).
            ctx.fillStyle = "#6e7280"
            ctx.font = "9px monospace"
            ctx.textAlign = "left"
            ctx.fillText(root.fmtTime(list[0].ts), padL, height - 4)
            ctx.textAlign = "center"
            ctx.fillText(root.fmtTime(list[Math.floor(n / 2)].ts), padL + pw * 0.5, height - 4)
            ctx.textAlign = "right"
            ctx.fillText(root.fmtTime(list[n - 1].ts), padL + pw, height - 4)
        }
    }

    MouseArea {
        anchors.fill: parent
        hoverEnabled: true
        onPositionChanged: function(mouse) {
            var n = (root.buckets || []).length
            if (n === 0) { root.hoverIdx = -1; return }
            var padL = 46; var padR = 8
            var pw = Math.max(1, width - padL - padR)
            var idx = Math.floor(((mouse.x - padL) / pw) * n)
            root.hoverIdx = (idx >= 0 && idx < n) ? idx : -1
        }
        onExited: root.hoverIdx = -1
    }

    Rectangle {
        visible: root.hoverIdx >= 0 && root.hoverIdx < (root.buckets || []).length
        property var cur: visible ? root.buckets[root.hoverIdx] : ({})
        x: {
            var n = Math.max(1, (root.buckets || []).length)
            var padL = 46; var pw = Math.max(1, root.width - 54)
            var rawX = padL + (root.hoverIdx + 0.5) * (pw / n) + 10
            return Math.min(root.width - width - 6, Math.max(padL + 4, rawX))
        }
        y: 8
        width: tipCol.implicitWidth + 18
        height: tipCol.implicitHeight + 14
        radius: 6
        color: "#121318"
        border.color: "#383b48"
        z: 10

        Column {
            id: tipCol
            anchors.centerIn: parent
            spacing: 2
            Label {
                text: root.fmtTime(parent.parent.cur.ts)
                color: "#9e9ea8"; font.pixelSize: 10; font.family: "monospace"; font.bold: true
            }
            Label {
                text: (pm.isRu ? "Оборвано в ядре: " : "Kernel aborts: ") + (parent.parent.cur.kernelAborts || 0)
                      + (pm.isRu ? "  •  На старте: " : "  •  Handshake: ") + (parent.parent.cur.handshakeBlocked || 0)
                      + "  •  DNS: " + (parent.parent.cur.dnsBlocked || 0)
                color: "#ff8080"; font.pixelSize: 10
            }
            Label {
                text: (pm.isRu ? "Не выпущено в сеть: " : "Blocked data: ") + root.fmtBytes(parent.parent.cur.blockedBytes || 0)
                      + " (" + (parent.parent.cur.blockedPackets || 0) + (pm.isRu ? " пак.)" : " pkts)")
                color: "#fbbf24"; font.pixelSize: 10
            }
            Label {
                text: (pm.isRu ? "Пропущено: " : "Allowed: ") + (parent.parent.cur.allowedAttempts || 0)
                      + (pm.isRu ? "  •  Трафик: " : "  •  Traffic: ") + root.fmtBytes((parent.parent.cur.allowedRxBytes || 0) + (parent.parent.cur.allowedTxBytes || 0))
                color: "#3df57f"; font.pixelSize: 10
            }
        }
    }
}
