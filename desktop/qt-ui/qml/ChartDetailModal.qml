import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

Rectangle {
    id: modal
    anchors.fill: parent
    color: "#cc0a0a0c"
    visible: false
    z: 95

    property string chartTitle: ""
    property bool isAppChart: false
    property int zoomSlices: 1 // 1 = 100%, 2 = 50%, 4 = 25%
    property int panOffset: 0  // index offset from the right edge (0 = latest)
    property int pinnedIndex: -1

    function open(title, appChart) {
        modal.chartTitle = title || (pm.isRu ? "Детализация графика" : "Chart Details")
        modal.isAppChart = !!appChart
        modal.zoomSlices = 1
        modal.panOffset = 0
        modal.pinnedIndex = -1
        modal.visible = true
        modal.forceActiveFocus()
    }

    function close() {
        modal.visible = false
    }

    function fullBins() {
        return (modal.isAppChart ? pm.selectedAppChartBins : pm.connChartBins) || []
    }

    function slicedBins() {
        var all = fullBins()
        if (all.length <= 2 || modal.zoomSlices <= 1) return all
        var count = Math.max(6, Math.round(all.length / modal.zoomSlices))
        var maxOffset = Math.max(0, all.length - count)
        var off = Math.max(0, Math.min(maxOffset, modal.panOffset))
        var endIdx = all.length - off
        var startIdx = Math.max(0, endIdx - count)
        return all.slice(startIdx, endIdx)
    }

    function summaryStats(list) {
        var sumA = 0, sumB = 0, peakA = 0, peakB = 0, rxSum = 0, txSum = 0
        for (var i = 0; i < list.length; i++) {
            var pt = list[i]
            var a = pm.chartDataMode ? (pt.rxBytes || 0) : (pt.allowed || 0)
            var b = pm.chartDataMode ? (pt.txBytes || 0) : (pt.blocked || 0)
            sumA += a; sumB += b
            if (a > peakA) peakA = a
            if (b > peakB) peakB = b
            rxSum += (pt.rxBytes || 0)
            txSum += (pt.txBytes || 0)
        }
        var n = Math.max(1, list.length)
        return {
            sumA: sumA, sumB: sumB,
            avgA: sumA / n, avgB: sumB / n,
            peakA: peakA, peakB: peakB,
            rxSum: rxSum, txSum: txSum
        }
    }

    function fmtBytes(b) {
        if (b >= 1073741824) return (b / 1073741824).toFixed(2) + " GB"
        if (b >= 1048576) return (b / 1048576).toFixed(2) + " MB"
        if (b >= 1024) return Math.round(b / 1024) + " KB"
        return Math.round(b) + " B"
    }

    Keys.onEscapePressed: modal.close()

    MouseArea { anchors.fill: parent; onClicked: modal.close() }

    Rectangle {
        anchors.centerIn: parent
        width: Math.min(parent.width - 64, 960)
        implicitHeight: detailCol.implicitHeight + 36
        radius: 8
        color: "#17181c"
        border.color: "#363b4a"

        MouseArea { anchors.fill: parent }

        ColumnLayout {
            id: detailCol
            anchors.left: parent.left; anchors.right: parent.right; anchors.top: parent.top
            anchors.margins: 18
            spacing: 12

            // Header row
            RowLayout {
                Layout.fillWidth: true
                spacing: 10
                Label {
                    text: modal.chartTitle
                    color: "#ffffff"; font.pixelSize: 16; font.bold: true
                    Layout.fillWidth: true; elide: Text.ElideRight
                }

                // Mode toggles (Connections / Data RX-TX + Internet / All)
                Rectangle {
                    height: 26; radius: 4; color: "#1d222c"; border.color: "#364054"
                    implicitWidth: modeLbl.implicitWidth + 16
                    Label {
                        id: modeLbl; anchors.centerIn: parent
                        text: pm.chartDataMode ? (pm.isRu ? "Трафик RX/TX" : "Traffic RX/TX") : (pm.isRu ? "Соединения" : "Connections")
                        color: "#89b7ff"; font.pixelSize: 11; font.bold: true
                    }
                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: pm.setChartDataMode(!pm.chartDataMode) }
                }

                Rectangle {
                    height: 26; radius: 4
                    property bool inetOn: modal.isAppChart ? pm.appChartInternetOnly : pm.dashboardChartInternetOnly
                    color: inetOn ? "#153224" : "#22242a"
                    border.color: inetOn ? "#1de966" : "#383b46"
                    implicitWidth: inetLbl.implicitWidth + 16
                    Label {
                        id: inetLbl; anchors.centerIn: parent
                        text: parent.inetOn ? (pm.isRu ? "Только Интернет" : "Internet Only") : (pm.isRu ? "Весь трафик" : "All Scopes")
                        color: parent.inetOn ? "#1de966" : "#cacad2"; font.pixelSize: 11; font.bold: true
                    }
                    MouseArea {
                        anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                        onClicked: {
                            if (modal.isAppChart) pm.setAppChartInternetOnly(!pm.appChartInternetOnly)
                            else pm.setDashboardChartInternetOnly(!pm.dashboardChartInternetOnly)
                        }
                    }
                }

                // Slice Zoom & Pan Controls
                Row {
                    spacing: 4
                    Repeater {
                        model: [ { z: 1, label: "100%" }, { z: 2, label: "50%" }, { z: 4, label: "25%" } ]
                        delegate: Rectangle {
                            height: 26; radius: 4; implicitWidth: zLbl.implicitWidth + 12
                            color: modal.zoomSlices === modelData.z ? "#283952" : "#1f2026"
                            border.color: modal.zoomSlices === modelData.z ? "#4e97fa" : "#30333d"
                            Label { id: zLbl; anchors.centerIn: parent; text: modelData.label; color: "#ffffff"; font.pixelSize: 10; font.bold: true }
                            MouseArea {
                                anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                onClicked: { modal.zoomSlices = modelData.z; modal.panOffset = 0; modal.pinnedIndex = -1 }
                            }
                        }
                    }
                    Rectangle {
                        visible: modal.zoomSlices > 1
                        width: 26; height: 26; radius: 4; color: "#1f2026"; border.color: "#30333d"
                        Label { anchors.centerIn: parent; text: "◀"; color: "#cacad4"; font.pixelSize: 10 }
                        MouseArea {
                            anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                            onClicked: {
                                var all = modal.fullBins()
                                var count = Math.max(6, Math.round(all.length / modal.zoomSlices))
                                modal.panOffset = Math.min(Math.max(0, all.length - count), modal.panOffset + Math.max(1, Math.floor(count / 3)))
                            }
                        }
                    }
                    Rectangle {
                        visible: modal.zoomSlices > 1
                        width: 26; height: 26; radius: 4; color: "#1f2026"; border.color: "#30333d"
                        Label { anchors.centerIn: parent; text: "▶"; color: "#cacad4"; font.pixelSize: 10 }
                        MouseArea {
                            anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                            onClicked: {
                                var all = modal.fullBins()
                                var count = Math.max(6, Math.round(all.length / modal.zoomSlices))
                                modal.panOffset = Math.max(0, modal.panOffset - Math.max(1, Math.floor(count / 3)))
                            }
                        }
                    }
                }

                Rectangle {
                    width: 26; height: 26; radius: 4; color: "#262830"
                    Label { anchors.centerIn: parent; text: "✕"; color: "#ffffff"; font.pixelSize: 11 }
                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: modal.close() }
                }
            }

            // Large Interactive Canvas
            Rectangle {
                Layout.fillWidth: true
                height: 310
                radius: 6
                color: "#111216"
                border.color: "#262832"

                ConnChartCanvas {
                    id: bigCanvas
                    anchors.fill: parent
                    anchors.margins: 10
                    showAxes: true
                    dataMode: pm.chartDataMode
                    bins: modal.slicedBins()
                    onChartClicked: {
                        if (bigCanvas.hoverIndex >= 0) modal.pinnedIndex = bigCanvas.hoverIndex
                    }
                }
            }

            // Selected / Hovered Point Inspector Strip
            Rectangle {
                Layout.fillWidth: true
                height: 34
                radius: 4
                color: "#1c1e24"
                border.color: "#292c36"
                property var curBins: modal.slicedBins()
                property int activeIdx: (bigCanvas.hoverIndex >= 0 && bigCanvas.hoverIndex < curBins.length)
                                        ? bigCanvas.hoverIndex
                                        : ((modal.pinnedIndex >= 0 && modal.pinnedIndex < curBins.length) ? modal.pinnedIndex : (curBins.length - 1))
                property var pt: (activeIdx >= 0 && activeIdx < curBins.length) ? curBins[activeIdx] : ({})

                RowLayout {
                    anchors.fill: parent; anchors.leftMargin: 12; anchors.rightMargin: 12; spacing: 16
                    Label {
                        text: (pm.isRu ? "Точка: " : "Bucket: ") + (parent.parent.pt.timeLabel || "—")
                        color: "#ffffff"; font.pixelSize: 11; font.bold: true
                    }
                    Label {
                        text: (pm.isRu ? "Разрешено: " : "Allowed: ") + (parent.parent.pt.allowed || 0)
                        color: "#2be876"; font.pixelSize: 11; font.bold: true
                    }
                    Label {
                        text: (pm.isRu ? "Блокировано: " : "Blocked: ") + (parent.parent.pt.blocked || 0)
                        color: "#f03c3c"; font.pixelSize: 11; font.bold: true
                    }
                    Label {
                        text: "↓ " + modal.fmtBytes(parent.parent.pt.rxBytes || 0) + "   ↑ " + modal.fmtBytes(parent.parent.pt.txBytes || 0)
                        color: "#89b7ff"; font.pixelSize: 11; font.bold: true
                    }
                    Item { Layout.fillWidth: true }
                    Label {
                        text: pm.isRu ? "Наведите на график или кликните по точке" : "Hover or click a point to inspect"
                        color: "#7a7d8a"; font.pixelSize: 10
                    }
                }
            }

            // Summary KPI Row
            RowLayout {
                Layout.fillWidth: true
                spacing: 10
                property var stats: modal.summaryStats(modal.slicedBins())
                Repeater {
                    model: [
                        {
                            label: pm.chartDataMode ? (pm.isRu ? "Всего ↓ RX" : "Total ↓ RX") : (pm.isRu ? "Всего разрешено" : "Total Allowed"),
                            val: pm.chartDataMode ? modal.fmtBytes(parent.stats.sumA) : String(Math.round(parent.stats.sumA)),
                            c: "#2be876"
                        },
                        {
                            label: pm.chartDataMode ? (pm.isRu ? "Всего ↑ TX" : "Total ↑ TX") : (pm.isRu ? "Всего заблокировано" : "Total Blocked"),
                            val: pm.chartDataMode ? modal.fmtBytes(parent.stats.sumB) : String(Math.round(parent.stats.sumB)),
                            c: pm.chartDataMode ? "#4e97fa" : "#f03c3c"
                        },
                        {
                            label: pm.chartDataMode ? (pm.isRu ? "Пик ↓ RX" : "Peak ↓ RX") : (pm.isRu ? "Пик разрешено" : "Peak Allowed"),
                            val: pm.chartDataMode ? modal.fmtBytes(parent.stats.peakA) : String(Math.round(parent.stats.peakA)),
                            c: "#d8dce6"
                        },
                        {
                            label: pm.chartDataMode ? (pm.isRu ? "Среднее ↓ RX" : "Avg ↓ RX") : (pm.isRu ? "Среднее / интервал" : "Avg / bucket"),
                            val: pm.chartDataMode ? modal.fmtBytes(parent.stats.avgA) : parent.stats.avgA.toFixed(1),
                            c: "#9ea2b0"
                        }
                    ]
                    delegate: Rectangle {
                        Layout.fillWidth: true
                        height: 48; radius: 5; color: "#1c1d22"; border.color: "#272a33"
                        ColumnLayout {
                            anchors.centerIn: parent; spacing: 2
                            Label { Layout.alignment: Qt.AlignHCenter; text: modelData.label; color: "#7f828f"; font.pixelSize: 10 }
                            Label { Layout.alignment: Qt.AlignHCenter; text: modelData.val; color: modelData.c; font.pixelSize: 14; font.bold: true }
                        }
                    }
                }
            }
        }
    }
}
