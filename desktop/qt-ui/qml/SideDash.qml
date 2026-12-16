import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

Rectangle {
    id: root
    color: pm.theme.bg || "#121213"

    signal openDashboard()
    signal openApp(string key)
    signal openMonitor()
    signal openXray()
    signal openNetworkSettings()
    signal openChartDetail(string title)
    signal openCreateProfile()
    signal openImportProfile()

    property string scoutSearch: ""
    property string scoutFilter: "all" // "all" | "xray" | "direct" | "blocked"
    property string scoutSort: "active" // "active" | "recent" | "added" | "xray" | "direct" | "blocked" | "name" | "traffic"
    property bool scoutDesc: false
    property bool showAllRegistered: true
    property var scoutAppsByKey: ({})
    property int scoutRev: 0

    ListModel {
        id: scoutAppsModel
    }

    function sortLabel() {
        if (scoutSort === "recent") return pm.isRu ? "Недавние" : "Recent"
        if (scoutSort === "added") return pm.isRu ? "Добавлены" : "Added"
        if (scoutSort === "xray") return "Xray"
        if (scoutSort === "direct") return pm.isRu ? "Инет" : "Net"
        if (scoutSort === "blocked") return pm.isRu ? "Блок" : "Blocked"
        if (scoutSort === "name") return pm.isRu ? "А–Я" : "A–Z"
        if (scoutSort === "traffic") return pm.isRu ? "Трафик" : "Traffic"
        return pm.isRu ? "Актив." : "Active"
    }

    function rebuildScoutModel(resetScroll) {
        if (!activeAppsList) return
        var q = root.scoutSearch
        var flt = root.scoutFilter
        var src = root.showAllRegistered ? (pm.allApps || []) : (pm.activeApps || [])
        var out = []
        for (var i = 0; i < src.length; i++) {
            var a = src[i]
            if (a.internal && pm.settingsExpertise < 2) continue
            if (q !== "" &&
                (a.name || "").toLowerCase().indexOf(q) < 0 &&
                (a.path || "").toLowerCase().indexOf(q) < 0 &&
                (a.id || "").toLowerCase().indexOf(q) < 0) continue
            if (flt === "xray" && (a.xrayCount || 0) <= 0 && !a.effectiveVpn) continue
            if (flt === "direct" && (a.directCount || 0) <= 0 && (a.effectiveVpn || a.blockInternet || a.action === "block")) continue
            if (flt === "blocked" && (a.blockedCount || 0) <= 0 && !a.blockInternet && a.action !== "block") continue
            out.push(a)
        }
        var srt = root.scoutSort
        var dirMul = root.scoutDesc ? -1 : 1
        out.sort(function(a, b) {
            var cmp = 0
            if (srt === "recent") {
                var aLive = ((a.alive || 0) > 0 || (a.sessionConns || 0) > 0) ? 1 : 0
                var bLive = ((b.alive || 0) > 0 || (b.sessionConns || 0) > 0) ? 1 : 0
                if (aLive !== bLive) cmp = bLive - aLive
                else cmp = (b.lastConnTs || 0) - (a.lastConnTs || 0)
            } else if (srt === "added") {
                cmp = (b.createdTs || 0) - (a.createdTs || 0)
            } else if (srt === "xray") {
                cmp = (b.xrayCount || 0) - (a.xrayCount || 0)
            } else if (srt === "direct") {
                cmp = (b.directCount || 0) - (a.directCount || 0)
            } else if (srt === "blocked") {
                cmp = (b.blockedCount || 0) - (a.blockedCount || 0)
            } else if (srt === "traffic") {
                cmp = ((b.rxBytes || 0) + (b.txBytes || 0)) - ((a.rxBytes || 0) + (a.txBytes || 0))
            } else if (srt === "name") {
                cmp = (a.name || "").toLowerCase().localeCompare((b.name || "").toLowerCase())
            } else {
                var da = (b.alive || 0) - (a.alive || 0)
                if (da !== 0) cmp = da
                else cmp = (b.sessionConns || 0) - (a.sessionConns || 0)
            }
            if (cmp === 0) {
                cmp = (a.name || "").toLowerCase().localeCompare((b.name || "").toLowerCase())
            }
            return cmp * dirMul
        })

        var byKey = {}
        for (var j = 0; j < out.length; j++) {
            var ak = out[j].key || ""
            if (ak !== "") byKey[ak] = out[j]
        }
        root.scoutAppsByKey = byKey
        root.scoutRev++

        var n = out.length
        var same = (scoutAppsModel.count === n)
        if (same) {
            for (var s = 0; s < n; s++) {
                if (scoutAppsModel.get(s).appKey !== out[s].key) { same = false; break }
            }
        }
        if (!same) {
            if (resetScroll) {
                scoutAppsModel.clear()
                for (var c = 0; c < n; c++) scoutAppsModel.append({ appKey: out[c].key })
                activeAppsList.positionViewAtBeginning()
            } else {
                var wanted = {}
                for (var w = 0; w < n; w++) wanted[out[w].key] = true
                for (var r = scoutAppsModel.count - 1; r >= 0; r--) {
                    if (!wanted[scoutAppsModel.get(r).appKey]) scoutAppsModel.remove(r, 1)
                }
                for (var idx = 0; idx < n; idx++) {
                    var k = out[idx].key
                    if (idx < scoutAppsModel.count && scoutAppsModel.get(idx).appKey === k) continue
                    var found = -1
                    for (var f = idx + 1; f < scoutAppsModel.count; f++) {
                        if (scoutAppsModel.get(f).appKey === k) { found = f; break }
                    }
                    if (found >= 0) scoutAppsModel.move(found, idx, 1)
                    else scoutAppsModel.insert(idx, { appKey: k })
                }
            }
        } else if (resetScroll) {
            activeAppsList.positionViewAtBeginning()
        }
    }

    onScoutSearchChanged: rebuildScoutModel(true)
    onScoutFilterChanged: rebuildScoutModel(true)
    onScoutSortChanged: rebuildScoutModel(true)
    onScoutDescChanged: rebuildScoutModel(true)
    onShowAllRegisteredChanged: rebuildScoutModel(true)

    Connections {
        target: pm
        function onAppsChanged() { root.rebuildScoutModel(false) }
    }

    Rectangle {
        anchors.right: parent.right; anchors.top: parent.top; anchors.bottom: parent.bottom
        width: 1; color: pm.theme.border || "#2c2c2c"
    }

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: 10
        spacing: 8

        // 1. Compact Header + Quick Profile Actions (Shield moved to top nav bar)
        RowLayout {
            Layout.fillWidth: true
            spacing: 6

            Label {
                text: !pm.connected ? pm.t("dash.offline", pm.lang) : (pm.paused ? pm.t("dash.paused", pm.lang) : pm.t("dash.protected", pm.lang))
                color: !pm.connected ? "#e01d1d" : (pm.paused ? "#e9d81d" : (pm.theme.textPrimary || "#e8e8ee"))
                font.pixelSize: 12; font.bold: true
                Layout.fillWidth: true
                MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.openDashboard() }
            }

            Rectangle {
                height: 22; width: 22; radius: 4
                color: pm.theme.card || "#1d1d21"; border.color: pm.theme.border || "#2c2c32"
                Label { anchors.centerIn: parent; text: "+"; color: pm.theme.textPrimary || "#ffffff"; font.pixelSize: 12; font.bold: true }
                ToolTip.visible: sdCrMa.containsMouse; ToolTip.text: pm.t("apps.newProfile", pm.lang); ToolTip.delay: 300
                MouseArea { id: sdCrMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: root.openCreateProfile() }
            }
            Rectangle {
                height: 22; width: 22; radius: 4
                color: pm.theme.card || "#1d1d21"; border.color: pm.theme.border || "#2c2c32"
                Label { anchors.centerIn: parent; text: "↓"; color: pm.theme.accent || "#89b7ff"; font.pixelSize: 11; font.bold: true }
                ToolTip.visible: sdImMa.containsMouse; ToolTip.text: pm.t("apps.import", pm.lang); ToolTip.delay: 300
                MouseArea { id: sdImMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: root.openImportProfile() }
            }
            Rectangle {
                height: 22; width: 22; radius: 4
                color: pm.theme.card || "#1d1d21"; border.color: pm.theme.border || "#2c2c32"
                Label { anchors.centerIn: parent; text: "↑"; color: pm.theme.textSecondary || "#cacaca"; font.pixelSize: 11; font.bold: true }
                ToolTip.visible: sdExMa.containsMouse; ToolTip.text: pm.t("app.export", pm.lang); ToolTip.delay: 300
                MouseArea { id: sdExMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: pm.exportProfiles([]) }
            }
        }

        // 2. Feature Scout Bar (History Book + Xray Mesh Icons + Node/Flag status like Angular!)
        ColumnLayout {
            Layout.fillWidth: true
            spacing: 5

            RowLayout {
                Layout.alignment: Qt.AlignHCenter
                spacing: 12

                // History book icon
                Item {
                    width: 24; height: 22
                    Canvas {
                        id: histIconCvs
                        anchors.centerIn: parent; width: 18; height: 18
                        Connections { target: pm; function onSettingsChanged() { histIconCvs.requestPaint() } }
                        onPaint: {
                            var ctx = getContext("2d")
                            ctx.clearRect(0, 0, width, height)
                            ctx.strokeStyle = pm.historyEnabled ? "#e4e4ec" : "#585862"
                            ctx.lineWidth = 1.4; ctx.lineCap = "round"; ctx.lineJoin = "round"
                            ctx.beginPath()
                            ctx.moveTo(9, 4.5); ctx.quadraticCurveTo(6, 2.5, 2.5, 3.2); ctx.lineTo(2.5, 13.8); ctx.quadraticCurveTo(6, 13.0, 9, 15.2)
                            ctx.moveTo(9, 4.5); ctx.quadraticCurveTo(12, 2.5, 15.5, 3.2); ctx.lineTo(15.5, 13.8); ctx.quadraticCurveTo(12, 13.0, 9, 15.2)
                            ctx.moveTo(9, 4.5); ctx.lineTo(9, 15.2)
                            ctx.stroke()
                        }
                        Component.onCompleted: requestPaint()
                    }
                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.openMonitor() }
                }

                // Xray 3-node circle mesh icon
                Item {
                    width: 24; height: 22
                    Canvas {
                        id: xrayIconCvs
                        anchors.centerIn: parent; width: 18; height: 18
                        Connections { target: pm; function onXrayChanged() { xrayIconCvs.requestPaint() } }
                        onPaint: {
                            var ctx = getContext("2d")
                            ctx.clearRect(0, 0, width, height)
                            ctx.strokeStyle = pm.xrayStatus.connected ? "#1de966" : "#888894"
                            ctx.lineWidth = 1.4; ctx.lineCap = "round"
                            ctx.beginPath(); ctx.arc(9, 9.5, 6.2, 0.25, 1.75); ctx.stroke()
                            ctx.beginPath(); ctx.arc(9, 9.5, 6.2, 2.25, 3.85); ctx.stroke()
                            ctx.beginPath(); ctx.arc(9, 9.5, 6.2, 4.5, 5.95); ctx.stroke()
                            ctx.fillStyle = pm.xrayStatus.connected ? "#1de966" : "#888894"
                            ctx.beginPath(); ctx.arc(9, 3.2, 1.6, 0, Math.PI * 2); ctx.fill()
                            ctx.beginPath(); ctx.arc(3.8, 12.6, 1.6, 0, Math.PI * 2); ctx.fill()
                            ctx.beginPath(); ctx.arc(14.2, 12.6, 1.6, 0, Math.PI * 2); ctx.fill()
                        }
                        Component.onCompleted: requestPaint()
                    }
                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.openXray() }
                }
            }

            // Xray ON/OFF + Exit Flag Pill
            Item {
                Layout.alignment: Qt.AlignHCenter
                implicitWidth: xrayPillRow.implicitWidth + 8
                implicitHeight: Math.max(20, xrayPillRow.implicitHeight)
                RowLayout {
                    id: xrayPillRow
                    anchors.centerIn: parent
                    spacing: 6
                    Rectangle {
                        width: 8; height: 8; radius: 4
                        color: pm.xrayStatus.connected ? "#1de966" : "#6c6c76"
                    }
                    Label {
                        text: pm.xrayStatus.connected ? ("Xray: ON") : "Xray: OFF"
                        color: pm.xrayStatus.connected ? "#1de966" : "#9696a2"
                        font.pixelSize: 11; font.bold: true
                    }
                    FlagBadge {
                        visible: !!pm.xrayStatus.connected && (pm.xrayStatus.exitCountry || "") !== ""
                        code: pm.xrayStatus.exitCountry || ""
                        badgeWidth: 18; badgeHeight: 12
                    }
                    Label {
                        visible: !!pm.xrayStatus.connected && (pm.xrayStatus.exitCountry || "") !== ""
                        text: pm.xrayStatus.exitCountry || ""
                        color: "#cacad4"; font.pixelSize: 11
                    }
                }
                MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.openXray() }
            }
        }

        // 3. Live Green (Allowed) / Red (Blocked) Connections Sparkline Graph
        Rectangle {
            visible: !pm.hideGraphs
            Layout.fillWidth: true
            height: 68
            radius: 5
            color: pm.theme.surface || "#18191d"
            border.color: chartHoverMa.containsMouse ? (pm.theme.borderStrong || "#3e4252") : (pm.theme.border || "#262830")

            ColumnLayout {
                anchors.fill: parent
                anchors.margins: 6
                spacing: 2

                RowLayout {
                    Layout.fillWidth: true
                    spacing: 6
                    Rectangle { width: 6; height: 6; radius: 3; color: "#2be876" }
                    Label {
                        text: pm.chartDataMode ? ("↓ " + pm.connRxStr) : pm.connAllowedTotal
                        color: "#2be876"; font.pixelSize: 10; font.bold: true
                    }
                    Rectangle { width: 6; height: 6; radius: 3; color: pm.chartDataMode ? "#4e97fa" : "#f03c3c" }
                    Label {
                        text: pm.chartDataMode ? ("↑ " + pm.connTxStr) : pm.connBlockedTotal
                        color: pm.chartDataMode ? "#4e97fa" : "#f03c3c"; font.pixelSize: 10; font.bold: true
                    }
                    Item { Layout.fillWidth: true }
                    Label {
                        text: pm.isRu ? "Монитор →" : "Monitor →"
                        color: "#767884"; font.pixelSize: 9
                        MouseArea {
                            anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                            onClicked: root.openMonitor()
                        }
                    }
                }

                ConnChartCanvas {
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    compact: true
                    showAxes: false
                    dataMode: pm.chartDataMode
                    bins: pm.connChartBins
                    onChartClicked: root.openChartDetail(pm.isRu ? "График активности" : "Activity Graph")
                }
            }

            MouseArea {
                id: chartHoverMa
                anchors.fill: parent; hoverEnabled: true; z: -1
            }
        }

        // Quick Network Kill-Switch & DNS Bar
        RowLayout {
            Layout.fillWidth: true
            spacing: 6
            Rectangle {
                Layout.fillWidth: true; height: 26; radius: 4
                color: pm.blockInternet ? "#3d1414" : "#1b1b1b"
                border.color: pm.blockInternet ? "#e01d1d" : "#2c2c2c"
                Label {
                    anchors.centerIn: parent
                    text: pm.blockInternet ? (pm.isRu ? "Инет: БЛОК" : "Net: BLOCK") : (pm.isRu ? "Инет: Вкл" : "Net: Open")
                    color: pm.blockInternet ? "#ff8888" : "#1de966"
                    font.pixelSize: 10; font.bold: true
                }
                MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: pm.updateSetting("filter/blockInternet", !pm.blockInternet) }
            }
            Rectangle {
                Layout.fillWidth: true; height: 26; radius: 4; color: "#1b1b1b"; border.color: "#2c2c2c"
                Label {
                    anchors.fill: parent; anchors.leftMargin: 6; anchors.rightMargin: 6
                    horizontalAlignment: Text.AlignHCenter; verticalAlignment: Text.AlignVCenter
                    text: "DNS: " + pm.dnsSummary
                    color: "#89b7ff"; font.pixelSize: 10; elide: Text.ElideRight
                }
                MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.openNetworkSettings() }
            }
        }

        // 3. Interactive Prompts (#2083 Allow All / Block All)
        Rectangle {
            Layout.fillWidth: true
            visible: pm.prompts.length > 0
            color: "#222222"
            border.color: "#e9d81d"
            radius: 4
            implicitHeight: promptCol.implicitHeight + 14

            ColumnLayout {
                id: promptCol
                anchors.left: parent.left; anchors.right: parent.right; anchors.top: parent.top
                anchors.margins: 7
                spacing: 6

                RowLayout {
                    Layout.fillWidth: true
                    Label {
                        text: pm.t("dash.prompts", pm.lang) + " (" + pm.prompts.length + ")"
                        color: "#e9d81d"; font.pixelSize: 10; font.bold: true; Layout.fillWidth: true
                    }
                    Button {
                        text: pm.t("dash.allowAll", pm.lang)
                        onClicked: pm.resolveAllPrompts(true)
                        background: Rectangle { color: "#143d24"; border.color: "#1de966"; radius: 3 }
                        contentItem: Text { text: parent.text; color: "#1de966"; font.pixelSize: 9; padding: 2 }
                    }
                    Button {
                        text: pm.t("dash.blockAll", pm.lang)
                        onClicked: pm.resolveAllPrompts(false)
                        background: Rectangle { color: "#3d1414"; border.color: "#e01d1d"; radius: 3 }
                        contentItem: Text { text: parent.text; color: "#e01d1d"; font.pixelSize: 9; padding: 2 }
                    }
                }

                Repeater {
                    model: pm.prompts
                    Rectangle {
                        Layout.fillWidth: true
                        height: 44
                        color: "#1b1b1b"; border.color: "#2c2c2c"; radius: 3
                        RowLayout {
                            anchors.fill: parent; anchors.margins: 5; spacing: 4
                            ColumnLayout {
                                Layout.fillWidth: true; spacing: 1
                                Label { text: modelData.title; color: "#ffffff"; font.pixelSize: 10; font.bold: true; elide: Text.ElideRight; Layout.fillWidth: true }
                                Label { text: modelData.message; color: "#ababab"; font.pixelSize: 9; elide: Text.ElideRight; Layout.fillWidth: true }
                            }
                            Button {
                                text: "✓"
                                onClicked: pm.resolvePrompt(modelData.id, true)
                                background: Rectangle { color: "#143d24"; radius: 2 }
                                contentItem: Text { text: parent.text; color: "#1de966"; font.pixelSize: 10 }
                            }
                            Button {
                                text: "✕"
                                onClicked: pm.resolvePrompt(modelData.id, false)
                                background: Rectangle { color: "#3d1414"; radius: 2 }
                                contentItem: Text { text: parent.text; color: "#e01d1d"; font.pixelSize: 10 }
                            }
                        }
                    }
                }
            }
        }

        // 4. Network Scout (All or Live Active Apps + Blue/Green/Red Counters & Filters)
        RowLayout {
            Layout.fillWidth: true
            spacing: 4
            Label {
                text: (root.showAllRegistered ? pm.t("apps.all", pm.lang) : pm.t("apps.active", pm.lang)).toUpperCase()
                color: pm.theme.textMuted || "#888888"; font.pixelSize: 10; font.bold: true; Layout.fillWidth: true
            }
            Rectangle {
                height: 18; radius: 3
                color: root.showAllRegistered ? (pm.theme.accentBg || "#173252") : (pm.theme.card || "#1d1d21")
                border.color: root.showAllRegistered ? (pm.theme.accent || "#4e97fa") : (pm.theme.border || "#2f3038")
                implicitWidth: sdAllLbl.implicitWidth + 8
                Label {
                    id: sdAllLbl; anchors.centerIn: parent
                    text: pm.isRu ? "Все" : "All"
                    color: root.showAllRegistered ? (pm.theme.textPrimary || "#ffffff") : (pm.theme.textMuted || "#7e808a")
                    font.pixelSize: 9; font.bold: root.showAllRegistered
                }
                MouseArea {
                    anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                    onClicked: root.showAllRegistered = !root.showAllRegistered
                }
            }
            Rectangle {
                height: 18; radius: 3
                color: pm.onlyNowApps ? "#173252" : "#1d1d21"
                border.color: pm.onlyNowApps ? "#4e97fa" : "#2f3038"
                implicitWidth: sdNowLbl.implicitWidth + 8
                Label {
                    id: sdNowLbl; anchors.centerIn: parent
                    text: pm.isRu ? "Сейчас" : "Live"
                    color: pm.onlyNowApps ? "#89b7ff" : "#7e808a"
                    font.pixelSize: 9; font.bold: pm.onlyNowApps
                }
                MouseArea {
                    anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                    onClicked: pm.setOnlyNowApps(!pm.onlyNowApps)
                }
            }
            Rectangle {
                visible: pm.sideXrayTotal > 0
                height: 18; radius: 3; color: "#15263c"; border.color: "#2b4d78"
                implicitWidth: sxLbl.implicitWidth + 8
                Label { id: sxLbl; anchors.centerIn: parent; text: pm.sideXrayTotal; color: "#4e97fa"; font.pixelSize: 9; font.bold: true }
                MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.scoutFilter = (root.scoutFilter === "xray" ? "all" : "xray") }
            }
            Rectangle {
                visible: pm.sideDirectTotal > 0
                height: 18; radius: 3; color: "#132c1d"; border.color: "#1f5a38"
                implicitWidth: sdLbl.implicitWidth + 8
                Label { id: sdLbl; anchors.centerIn: parent; text: pm.sideDirectTotal; color: "#1de966"; font.pixelSize: 9; font.bold: true }
                MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.scoutFilter = (root.scoutFilter === "direct" ? "all" : "direct") }
            }
            Rectangle {
                visible: pm.sideBlockedTotal > 0
                height: 18; radius: 3; color: "#321515"; border.color: "#6b2424"
                implicitWidth: sbLbl.implicitWidth + 8
                Label { id: sbLbl; anchors.centerIn: parent; text: pm.sideBlockedTotal; color: "#f03c3c"; font.pixelSize: 9; font.bold: true }
                MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.scoutFilter = (root.scoutFilter === "blocked" ? "all" : "blocked") }
            }
            Label {
                text: (root.scoutFilter !== "all" || root.scoutSearch !== "") ? (scoutAppsModel.count + "/" + pm.activeApps.length) : scoutAppsModel.count
                color: "#cacad4"; font.pixelSize: 10; font.bold: true
            }
        }

        TextField {
            Layout.fillWidth: true
            placeholderText: pm.t("apps.search", pm.lang)
            placeholderTextColor: "#666666"
            color: "#ffffff"
            font.pixelSize: 11
            onTextChanged: root.scoutSearch = text.trim().toLowerCase()
            background: Rectangle { color: "#1b1b1b"; border.color: "#2c2c2c"; radius: 4 }
        }

        RowLayout {
            Layout.fillWidth: true
            spacing: 4

            Repeater {
                model: [
                    { id: "all",     label: pm.isRu ? "Все" : "All",   c: "#cacad4" },
                    { id: "xray",    label: "Xray",                    c: "#4e97fa" },
                    { id: "direct",  label: pm.isRu ? "Инет" : "Net",  c: "#1de966" },
                    { id: "blocked", label: pm.isRu ? "Блок" : "Blk",  c: "#f03c3c" }
                ]
                delegate: Rectangle {
                    height: 22; radius: 3
                    implicitWidth: sfLbl.implicitWidth + 10
                    color: root.scoutFilter === modelData.id ? "#252730" : "#18181b"
                    border.color: root.scoutFilter === modelData.id ? modelData.c : "#2a2a2f"
                    Label {
                        id: sfLbl; anchors.centerIn: parent
                        text: modelData.label
                        color: root.scoutFilter === modelData.id ? modelData.c : "#888892"
                        font.pixelSize: 9; font.bold: root.scoutFilter === modelData.id
                    }
                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.scoutFilter = modelData.id }
                }
            }
            Item { Layout.fillWidth: true }

            Rectangle {
                id: sortDropBtn
                height: 22; radius: 3
                implicitWidth: sortBtnRow.implicitWidth + 10
                color: sortDropMa.containsMouse ? "#23252e" : "#1d1e24"
                border.color: "#2e313d"
                RowLayout {
                    id: sortBtnRow
                    anchors.centerIn: parent; spacing: 3
                    Label { text: "↕ " + root.sortLabel(); color: "#9eb8e2"; font.pixelSize: 9; font.bold: true }
                    Label { text: "▾"; color: "#8e909c"; font.pixelSize: 9 }
                }
                MouseArea {
                    id: sortDropMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                    onClicked: sortMenu.open()
                }
                Menu {
                    id: sortMenu
                    x: Math.min(0, parent.width - width)
                    y: parent.height + 2
                    width: 150
                    background: Rectangle { color: "#1c1d23"; border.color: "#343744"; radius: 5 }
                    Repeater {
                        model: [
                            { id: "active",  label: pm.isRu ? "Активные" : "Active" },
                            { id: "recent",  label: pm.isRu ? "Недавние подключения" : "Recently Connected" },
                            { id: "added",   label: pm.isRu ? "Дата добавления" : "Date Added" },
                            { id: "xray",    label: "Xray" },
                            { id: "direct",  label: pm.isRu ? "Интернет" : "Internet" },
                            { id: "blocked", label: pm.isRu ? "Блокированные" : "Blocked" },
                            { id: "traffic", label: pm.isRu ? "Трафик" : "Traffic" },
                            { id: "name",    label: pm.isRu ? "Имя А–Я" : "Name A–Z" }
                        ]
                        delegate: MenuItem {
                            height: 28
                            contentItem: RowLayout {
                                spacing: 6
                                Label { text: root.scoutSort === modelData.id ? "✓" : ""; color: "#4e97fa"; font.pixelSize: 10; Layout.preferredWidth: 12 }
                                Label { text: modelData.label; color: root.scoutSort === modelData.id ? "#ffffff" : "#cacad4"; font.pixelSize: 10; font.bold: root.scoutSort === modelData.id; Layout.fillWidth: true }
                            }
                            background: Rectangle { color: highlighted ? "#282c38" : "transparent"; radius: 3 }
                            onTriggered: root.scoutSort = modelData.id
                        }
                    }
                }
            }
            Rectangle {
                height: 22; width: 22; radius: 3
                color: pm.theme.card || "#1d1e24"
                border.color: root.scoutDesc ? (pm.theme.accent || "#4e97fa") : (pm.theme.border || "#2e313d")
                Label {
                    anchors.centerIn: parent
                    text: root.scoutDesc ? "↓" : "↑"
                    color: root.scoutDesc ? (pm.theme.accent || "#89b7ff") : (pm.theme.textSecondary || "#9e9ea6")
                    font.pixelSize: 11; font.bold: true
                }
                ToolTip.visible: revSortMa.containsMouse; ToolTip.text: pm.isRu ? "Обратить сортировку" : "Reverse sort"; ToolTip.delay: 300
                MouseArea { id: revSortMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: root.scoutDesc = !root.scoutDesc }
            }
        }

        ListView {
            id: activeAppsList
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            cacheBuffer: 600
            spacing: 4
            model: scoutAppsModel
            ScrollBar.vertical: PmScrollBar {}
            PmWheelHelper {}
            Component.onCompleted: root.rebuildScoutModel(true)
            delegate: Rectangle {
                readonly property var appItem: {
                    var _r = root.scoutRev
                    return root.scoutAppsByKey[model.appKey] || ({})
                }
                readonly property bool isAppBlocked: !!(appItem.blockInternet || appItem.action === "block")
                width: ListView.view.width
                height: (appItem.path || "") !== "" ? 46 : 38
                radius: 4
                color: appScoutMa.containsMouse ? (pm.theme.cardHover || "#292929") : (pm.theme.card || "#202020")
                border.color: pm.theme.border || "transparent"
                RowLayout {
                    anchors.fill: parent; anchors.margins: 7; spacing: 6
                    Rectangle {
                        width: 24; height: 24; radius: 6
                        property bool iconReady: scoutIconImg.status === Image.Ready && scoutIconImg.implicitWidth > 1
                        color: iconReady ? "transparent" : (appItem.avatarColor || "#2c2c2c")
                        Image {
                            id: scoutIconImg
                            anchors.fill: parent
                            fillMode: Image.PreserveAspectFit
                            smooth: true
                            source: "image://appicon/" + (appItem.iconKey || "") + "?v=" + pm.iconVersion
                            visible: parent.iconReady
                        }
                        Label {
                            visible: !parent.iconReady
                            anchors.centerIn: parent; text: appItem.initials || ""; color: "#ffffff"; font.pixelSize: 9; font.bold: true
                        }
                    }
                    ColumnLayout {
                        Layout.fillWidth: true; spacing: 1
                        Label { text: appItem.name || ""; color: pm.theme.textPrimary || "#f0f0f5"; font.pixelSize: 11; font.bold: true; elide: Text.ElideRight; Layout.fillWidth: true }
                        Label {
                            visible: (appItem.path || "") !== ""
                            text: appItem.path || ""
                            color: pm.theme.textMuted || "#76767e"; font.pixelSize: 9; elide: Text.ElideMiddle; Layout.fillWidth: true
                        }
                    }
                    Rectangle {
                        z: 2
                        height: 20; radius: 3
                        color: isAppBlocked ? "#7a1515" : "#154428"
                        border.color: isAppBlocked ? "#e01d1d" : "#226b3f"
                        implicitWidth: sdBlkLbl.implicitWidth + 10
                        Label {
                            id: sdBlkLbl; anchors.centerIn: parent
                            text: isAppBlocked ? (pm.isRu ? "Блок" : "Block") : (pm.isRu ? "Разр." : "Allow")
                            color: isAppBlocked ? "#ffd0d0" : "#8cf5b0"
                            font.pixelSize: 9; font.bold: true
                        }
                        MouseArea {
                            anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                            onClicked: function(m) {
                                m.accepted = true
                                var ak = appItem.key || model.appKey
                                if (!ak) return
                                if (appItem.action === "block" && !appItem.blockInternet) {
                                    pm.setAppAction(ak, "permit")
                                } else {
                                    pm.setAppSetting(ak, "filter/blockInternet", !appItem.blockInternet)
                                }
                            }
                        }
                    }
                    Row {
                        spacing: 3
                        Rectangle {
                            visible: (appItem.xrayCount || 0) > 0
                            height: 18; radius: 3; color: "#15263c"; border.color: "#294c7a"
                            implicitWidth: xcLbl.implicitWidth + 7
                            Label { id: xcLbl; anchors.centerIn: parent; text: appItem.xrayCount || 0; color: "#4e97fa"; font.pixelSize: 9; font.bold: true; font.family: "monospace" }
                        }
                        Rectangle {
                            visible: (appItem.directCount || 0) > 0
                            height: 18; radius: 3; color: "#132c1d"; border.color: "#1e5938"
                            implicitWidth: dcLbl.implicitWidth + 7
                            Label { id: dcLbl; anchors.centerIn: parent; text: appItem.directCount || 0; color: "#1de966"; font.pixelSize: 9; font.bold: true; font.family: "monospace" }
                        }
                        Rectangle {
                            visible: (appItem.blockedCount || 0) > 0
                            height: 18; radius: 3; color: "#321515"; border.color: "#6b2424"
                            implicitWidth: bcLbl.implicitWidth + 7
                            Label { id: bcLbl; anchors.centerIn: parent; text: appItem.blockedCount || 0; color: "#f03c3c"; font.pixelSize: 9; font.bold: true; font.family: "monospace" }
                        }
                    }
                }
                MouseArea {
                    id: appScoutMa
                    z: -1
                    anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                    onClicked: root.openApp(appItem.key || model.appKey)
                }
            }
        }

        // 5. Alerts Strip
        ColumnLayout {
            Layout.fillWidth: true
            visible: pm.alerts.length > 0
            spacing: 4
            RowLayout {
                Layout.fillWidth: true
                Label { text: pm.t("dash.alerts", pm.lang) + " (" + pm.alerts.length + ")"; color: "#888888"; font.pixelSize: 10; Layout.fillWidth: true }
                Label {
                    text: pm.t("mon.clear", pm.lang); color: "#4e97fa"; font.pixelSize: 10
                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: pm.clearNotifications() }
                }
            }
            Repeater {
                model: pm.alerts.slice(0, 3)
                Rectangle {
                    Layout.fillWidth: true; height: 34; radius: 3; color: "#1b1b1b"; border.color: "#2c2c2c"
                    ColumnLayout {
                        anchors.fill: parent; anchors.margins: 4; spacing: 0
                        Label { text: modelData.title; color: "#ffffff"; font.pixelSize: 10; font.bold: true; elide: Text.ElideRight; Layout.fillWidth: true }
                        Label { text: modelData.message; color: "#ababab"; font.pixelSize: 9; elide: Text.ElideRight; Layout.fillWidth: true }
                    }
                }
            }
        }
    }
}
