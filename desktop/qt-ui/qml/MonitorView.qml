import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

Item {
    id: root
    signal openApp(string key)
    signal openChartDetail(string title)

    property string expandedId: ""
    property real savedConnY: 0
    property bool resetConnScroll: false
    property bool groupByDomain: false
    property var expandedDomains: ({})
    property var groupedDomains: []

    function verdictLabel(verdict, tunneled) {
        var v = String(verdict || "accept").toLowerCase()
        if (v === "block") return pm.isRu ? "БЛОК" : "BLOCKED"
        if (v === "drop") return pm.isRu ? "СБРОС" : "DROPPED"
        if (v === "failed") return pm.isRu ? "ОШИБКА" : "FAILED"
        if (v === "ask") return pm.isRu ? "ЗАПРОС" : "PROMPT"
        if (v === "undecided") return pm.isRu ? "ОЖИДАНИЕ" : "PENDING"
        if (v === "reroute-splittun") return pm.isRu ? "ТУННЕЛЬ" : "SPLIT TUN"
        if (tunneled || v === "tunneled" || v === "reroute-spn") return "XRAY VPN"
        return pm.isRu ? "РАЗРЕШЕНО" : "ALLOWED"
    }

    function verdictBg(verdict, tunneled) {
        var v = String(verdict || "accept").toLowerCase()
        if (v === "block" || v === "drop" || v === "failed") return "#3d1414"
        if (v === "ask") return "#3b3612"
        if (v === "undecided") return "#282a34"
        if (v === "reroute-splittun") return "#123842"
        if (tunneled || v === "tunneled" || v === "reroute-spn") return "#173256"
        return "#123821"
    }

    function verdictFg(verdict, tunneled) {
        var v = String(verdict || "accept").toLowerCase()
        if (v === "block" || v === "drop" || v === "failed") return "#ff6b6b"
        if (v === "ask") return "#e9d81d"
        if (v === "undecided") return "#9ca3af"
        if (v === "reroute-splittun") return "#38bdf8"
        if (tunneled || v === "tunneled" || v === "reroute-spn") return "#60a5fa"
        return "#1de966"
    }

    function scopeLabel(scope) {
        var s = String(scope || "").toLowerCase()
        if (!pm.isRu) return scope || ""
        if (s.indexOf("internet") >= 0) return "Интернет"
        if (s.indexOf("lan") >= 0) return "Локальная сеть"
        if (s.indexOf("local") >= 0 || s.indexOf("host") >= 0) return "Этот ПК"
        return scope || ""
    }

    function rebuildDomainGroups() {
        if (!groupByDomain) {
            groupedDomains = []
            return
        }
        var map = {}
        var order = []
        var cnt = pm.connectionsModel.count
        for (var i = 0; i < cnt; i++) {
            var idx = pm.connectionsModel.index(i, 0)
            var dom = pm.connectionsModel.data(idx, 259) || "" // TargetRole
            if (dom === "") dom = "-"
            var verdict = pm.connectionsModel.data(idx, 267) || "" // VerdictRole
            var isBlk = (verdict === "block" || verdict === "drop" || verdict === "failed")
            if (!map[dom]) {
                map[dom] = { domain: dom, total: 0, blocked: 0, allowed: 0, items: [] }
                order.push(map[dom])
            }
            map[dom].total++
            if (isBlk) map[dom].blocked++
            else map[dom].allowed++
            map[dom].items.push({
                connId: pm.connectionsModel.data(idx, 257),
                ip: pm.connectionsModel.data(idx, 261),
                port: pm.connectionsModel.data(idx, 262),
                proto: pm.connectionsModel.data(idx, 263),
                country: pm.connectionsModel.data(idx, 264),
                app: pm.connectionsModel.data(idx, 265),
                profileKey: pm.connectionsModel.data(idx, 258),
                verdict: verdict,
                tunneled: pm.connectionsModel.data(idx, 268),
                bytes: pm.connectionsModel.data(idx, 271),
                timeStr: pm.connectionsModel.data(idx, 275)
            })
        }
        groupedDomains = order
    }

    onGroupByDomainChanged: rebuildDomainGroups()
    Connections {
        target: pm.connectionsModel
        function onModelReset() { if (root.groupByDomain) root.rebuildDomainGroups() }
        function onDataChanged() { if (root.groupByDomain) root.rebuildDomainGroups() }
    }

    function applySearch(q) {
        root.resetConnScroll = true
        searchField.text = q || ""
        pm.connectionsModel.searchQuery = q || ""
    }

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: 24
        spacing: 12

        // Top Toolbar: Title, Count, History Depth (500 / 2000 / 5000), Search, Refresh, Clear
        RowLayout {
            Layout.fillWidth: true
            spacing: 10

            Label {
                text: pm.t("mon.title", pm.lang)
                color: pm.theme.textPrimary || "#ffffff"
                font.pixelSize: 20
                font.bold: true
            }

            Rectangle {
                height: 22; radius: 11; color: pm.theme.card || "#222328"
                implicitWidth: cntLbl.implicitWidth + 16
                Label {
                    id: cntLbl; anchors.centerIn: parent
                    text: (pm.isRu ? "На стр.: " : "Page: ") + pm.connectionsModel.count
                          + (pm.isRu ? " из " : " of ") + pm.connectionsModel.totalFilteredCount
                          + (pm.historyLoading ? " ↻" : "")
                    color: pm.historyLoading ? "#89b7ff" : (pm.theme.textSecondary || "#9e9ea6"); font.pixelSize: 11
                }
                MouseArea { id: cntMa; anchors.fill: parent; hoverEnabled: true; acceptedButtons: Qt.NoButton }
                ToolTip.visible: cntMa.containsMouse
                ToolTip.text: pm.isRu
                              ? "Показано записей на текущей странице из общего числа по фильтру"
                              : "Connections shown on this page out of total matching filter"
                ToolTip.delay: 250
            }

            // History Retention Depth Selector (500 .. 50000)
            Row {
                spacing: 4
                Label {
                    anchors.verticalCenter: parent.verticalCenter
                    text: pm.isRu ? "История:" : "History:"
                    color: "#76767e"; font.pixelSize: 10
                }
                Repeater {
                    model: [ 500, 2000, 5000, 20000, 50000 ]
                    delegate: Rectangle {
                        height: 22; radius: 4
                        implicitWidth: limLbl.implicitWidth + 10
                        color: pm.historyLimit === modelData ? "#1c3354" : "#1c1c1e"
                        border.color: pm.historyLimit === modelData ? "#4e97fa" : "#2a2a2e"
                        Label {
                            id: limLbl; anchors.centerIn: parent
                            text: modelData >= 10000 ? (modelData / 1000) + "k" : modelData
                            color: pm.historyLimit === modelData ? "#ffffff" : "#888894"
                            font.pixelSize: 10; font.bold: pm.historyLimit === modelData
                        }
                        MouseArea {
                            id: limMa
                            anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                            onClicked: pm.setHistoryLimit(modelData)
                        }
                        ToolTip.visible: limMa.containsMouse
                        ToolTip.text: pm.isRu
                                      ? ("Загружать последние " + modelData + " соединений из истории")
                                      : ("Load last " + modelData + " connections from history")
                        ToolTip.delay: 300
                    }
                }
            }

            Rectangle {
                height: 22; radius: 4
                color: pm.connectionsModel.hideDnsNoise ? "#1c3354" : "#1c1c1e"
                border.color: pm.connectionsModel.hideDnsNoise ? "#4e97fa" : "#2a2a2e"
                implicitWidth: dnsHideLbl.implicitWidth + 12
                Label {
                    id: dnsHideLbl; anchors.centerIn: parent
                    text: pm.isRu ? "Скрыть DNS" : "Hide DNS"
                    color: pm.connectionsModel.hideDnsNoise ? "#89b7ff" : "#888894"
                    font.pixelSize: 10; font.bold: pm.connectionsModel.hideDnsNoise
                }
                MouseArea {
                    anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                    onClicked: pm.connectionsModel.hideDnsNoise = !pm.connectionsModel.hideDnsNoise
                }
            }

            Rectangle {
                height: 22; radius: 4
                color: pm.connectionsModel.hideLocalhost ? "#1c3354" : "#1c1c1e"
                border.color: pm.connectionsModel.hideLocalhost ? "#4e97fa" : "#2a2a2e"
                implicitWidth: localHideLbl.implicitWidth + 12
                Label {
                    id: localHideLbl; anchors.centerIn: parent
                    text: pm.isRu ? "Скрыть локалхост" : "Hide Localhost"
                    color: pm.connectionsModel.hideLocalhost ? "#89b7ff" : "#888894"
                    font.pixelSize: 10; font.bold: pm.connectionsModel.hideLocalhost
                }
                MouseArea {
                    anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                    onClicked: {
                        pm.connectionsModel.hideLocalhost = !pm.connectionsModel.hideLocalhost
                        if (pm.connectionsModel.hideLocalhost && pm.connectionsModel.scopeLocal) {
                            pm.connectionsModel.scopeLocal = false
                        }
                    }
                }
            }

            Rectangle {
                height: 22; radius: 4
                color: root.groupByDomain ? (pm.theme.accentBg || "#1c3354") : (pm.theme.card || "#1c1c1e")
                border.color: root.groupByDomain ? (pm.theme.accent || "#4e97fa") : (pm.theme.border || "#2a2a2e")
                implicitWidth: grpDomLbl.implicitWidth + 12
                Label {
                    id: grpDomLbl; anchors.centerIn: parent
                    text: pm.isRu ? "Групп. домен" : "Group Domain"
                    color: root.groupByDomain ? "#89b7ff" : (pm.theme.textMuted || "#888894")
                    font.pixelSize: 10; font.bold: root.groupByDomain
                }
                MouseArea {
                    anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                    onClicked: root.groupByDomain = !root.groupByDomain
                }
            }

            Rectangle {
                width: 24; height: 22; radius: 4; color: pm.theme.card || "#1c1d22"; border.color: pm.theme.border || "#2c2e38"
                Label { anchors.centerIn: parent; text: "↻"; color: "#89b7ff"; font.pixelSize: 12; font.bold: true }
                MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: pm.refreshHistory() }
            }

            Item { Layout.fillWidth: true }

            TextField {
                id: searchField
                Layout.preferredWidth: 250
                height: 30
                placeholderText: pm.isRu ? "Фильтр: домен, IP, порт (port:443), приложение..." : "Filter: domain, IP, port (port:443), app..."
                placeholderTextColor: "#66666e"
                color: "#ffffff"
                font.pixelSize: 12
                onTextChanged: pm.connectionsModel.searchQuery = text
                background: Rectangle {
                    color: "#1b1b1d"; radius: 4
                    border.color: parent.activeFocus ? "#4e97fa" : "#2c2c30"
                }
            }

            Rectangle {
                height: 30; radius: 4
                color: clrMa.containsMouse ? "#381c1c" : "#241919"
                border.color: "#522525"
                implicitWidth: clrLbl.implicitWidth + 18
                Label { id: clrLbl; anchors.centerIn: parent; text: pm.t("mon.clear", pm.lang); color: "#e88b8b"; font.pixelSize: 11 }
                MouseArea {
                    id: clrMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                    onClicked: pm.clearHistory()
                }
            }
        }

        // Independent Multi-Select Scope + Direction + Verdict Chips Bar
        Flow {
            Layout.fillWidth: true
            spacing: 12

            Row {
                spacing: 4
                component ScopeChip: Rectangle {
                    id: chip
                    property string label: ""
                    property bool act: false
                    signal clicked()
                    height: 24; radius: 12
                    implicitWidth: scLbl.implicitWidth + 16
                    color: chip.act ? "#1b3352" : "#1c1c1e"
                    border.color: chip.act ? "#4e97fa" : "#2a2a2e"
                    Label { id: scLbl; anchors.centerIn: parent; text: chip.label; color: chip.act ? "#ffffff" : "#8e8e94"; font.pixelSize: 11; font.bold: chip.act }
                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: chip.clicked() }
                }
                ScopeChip {
                    label: pm.t("mon.all", pm.lang)
                    act: !pm.connectionsModel.scopeInternet && !pm.connectionsModel.scopeLan && !pm.connectionsModel.scopeLocal
                    color: act ? "#2d2f38" : "#1c1c1e"
                    onClicked: {
                        pm.connectionsModel.scopeInternet = false
                        pm.connectionsModel.scopeLan = false
                        pm.connectionsModel.scopeLocal = false
                    }
                }
                ScopeChip {
                    label: pm.t("mon.internet", pm.lang)
                    act: pm.connectionsModel.scopeInternet
                    onClicked: pm.connectionsModel.scopeInternet = !pm.connectionsModel.scopeInternet
                }
                ScopeChip {
                    label: pm.t("mon.lan", pm.lang)
                    act: pm.connectionsModel.scopeLan
                    onClicked: pm.connectionsModel.scopeLan = !pm.connectionsModel.scopeLan
                }
                ScopeChip {
                    label: pm.t("mon.local", pm.lang)
                    act: pm.connectionsModel.scopeLocal
                    onClicked: {
                        pm.connectionsModel.scopeLocal = !pm.connectionsModel.scopeLocal
                        if (pm.connectionsModel.scopeLocal) pm.connectionsModel.hideLocalhost = false
                    }
                }
            }

            Row {
                spacing: 4
                Repeater {
                    model: [
                        { id: "all",      label: pm.isRu ? "Все напр." : "Any Dir" },
                        { id: "outbound", label: pm.isRu ? "↗ Исходящие" : "↗ Outbound" },
                        { id: "inbound",  label: "↙ " + pm.t("mon.inbound", pm.lang) }
                    ]
                    delegate: Rectangle {
                        height: 24; radius: 12
                        implicitWidth: drLbl.implicitWidth + 16
                        color: pm.connectionsModel.dirFilter === modelData.id ? "#2d2f38" : "#1c1c1e"
                        border.color: pm.connectionsModel.dirFilter === modelData.id ? "#4e97fa" : "#2a2a2e"
                        Label { id: drLbl; anchors.centerIn: parent; text: modelData.label; color: pm.connectionsModel.dirFilter === modelData.id ? "#ffffff" : "#8e8e94"; font.pixelSize: 11; font.bold: pm.connectionsModel.dirFilter === modelData.id }
                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: pm.connectionsModel.dirFilter = modelData.id }
                    }
                }
            }

            Row {
                spacing: 4
                Repeater {
                    model: [
                        { id: "all",    label: pm.t("mon.all", pm.lang),       accent: "#4e97fa" },
                        { id: "permit", label: pm.t("mon.permitted", pm.lang), accent: "#1de966" },
                        { id: "xray",   label: "Xray VPN",            accent: "#4e97fa" },
                        { id: "block",  label: pm.t("mon.blocked", pm.lang),   accent: "#e01d1d" }
                    ]
                    delegate: Rectangle {
                        height: 24; radius: 12
                        implicitWidth: vdLbl.implicitWidth + 16
                        color: pm.connectionsModel.verdictFilter === modelData.id ? "#26262b" : "#1c1c1e"
                        border.color: pm.connectionsModel.verdictFilter === modelData.id ? modelData.accent : "#2a2a2e"
                        Label {
                            id: vdLbl; anchors.centerIn: parent
                            text: modelData.label
                            color: pm.connectionsModel.verdictFilter === modelData.id ? modelData.accent : "#8e8e94"
                            font.pixelSize: 11; font.bold: pm.connectionsModel.verdictFilter === modelData.id
                        }
                        MouseArea {
                            anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                            onClicked: pm.connectionsModel.verdictFilter = modelData.id
                        }
                    }
                }
            }
        }

        // Green (Allowed) / Red (Blocked) Live Connections or Traffic Graph Strip
        Rectangle {
            visible: !pm.hideGraphs
            Layout.fillWidth: true
            height: 104
            radius: 6
            color: pm.theme.surfaceAlt || "#16171a"
            border.color: pm.theme.border || "#24262e"

            ColumnLayout {
                anchors.fill: parent
                anchors.leftMargin: 12; anchors.rightMargin: 12; anchors.topMargin: 6; anchors.bottomMargin: 6
                spacing: 4

                PmChartHeader {
                    compact: true
                    showInternetToggle: true
                    internetOnly: pm.dashboardChartInternetOnly
                    onToggleInternet: pm.setDashboardChartInternetOnly(!pm.dashboardChartInternetOnly)
                    title: pm.isRu
                           ? (pm.chartDataMode ? "График данных (RX / TX)" : "График соединений (Разрешено / Блок)")
                           : (pm.chartDataMode ? "Data Volume Graph (RX / TX)" : "Connections Graph (Allowed / Blocked)")
                    okCount: pm.dashboardChartInternetOnly ? pm.connInetAllowedTotal : pm.connAllowedTotal
                    blockedCount: pm.dashboardChartInternetOnly ? pm.connInetBlockedTotal : pm.connBlockedTotal
                    rxStr: pm.dashboardChartInternetOnly ? pm.connInetRxStr : pm.connRxStr
                    txStr: pm.dashboardChartInternetOnly ? pm.connInetTxStr : pm.connTxStr
                }

                ConnChartCanvas {
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    compact: true
                    showAxes: true
                    dataMode: pm.chartDataMode
                    bins: pm.connChartBins
                    onChartClicked: root.openChartDetail(pm.isRu ? "Монитор — детализация графика" : "Monitor — Chart Details")
                }
            }
        }

        // Strictly Aligned Portmaster Connection Table
        Rectangle {
            Layout.fillWidth: true
            Layout.fillHeight: true
            color: pm.theme.surfaceAlt || "#161618"
            radius: 6
            border.color: pm.theme.border || "#242428"

            ColumnLayout {
                anchors.fill: parent
                spacing: 0

                // Grouped by Domain View (Ctrl+Click on folded header copies domain without unfolding)
                ListView {
                    visible: root.groupByDomain
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    clip: true
                    spacing: 4
                    model: root.groupedDomains
                    ScrollBar.vertical: PmScrollBar {}
                    PmWheelHelper {}
                    delegate: Rectangle {
                        width: ListView.view.width
                        property bool isOpen: !!root.expandedDomains[modelData.domain]
                        implicitHeight: grpCol.implicitHeight + 10
                        radius: 4
                        color: pm.theme.card || "#1b1b1e"
                        border.color: pm.theme.border || "#26262b"
                        ColumnLayout {
                            id: grpCol
                            anchors.left: parent.left; anchors.right: parent.right; anchors.top: parent.top
                            anchors.margins: 6
                            spacing: 4
                            RowLayout {
                                Layout.fillWidth: true
                                spacing: 8
                                Label { text: isOpen ? "▾" : "▸"; color: pm.theme.textMuted || "#888894"; font.pixelSize: 11 }
                                Label {
                                    text: modelData.domain
                                    color: pm.theme.textPrimary || "#ffffff"; font.pixelSize: 12; font.bold: true
                                    elide: Text.ElideRight; Layout.fillWidth: true
                                }
                                Rectangle {
                                    height: 18; radius: 3; color: "#134e2a"
                                    implicitWidth: gaLbl.implicitWidth + 10
                                    Label { id: gaLbl; anchors.centerIn: parent; text: modelData.allowed + (pm.isRu ? " разр." : " OK"); color: "#8cf5b0"; font.pixelSize: 9; font.bold: true }
                                }
                                Rectangle {
                                    visible: modelData.blocked > 0
                                    height: 18; radius: 3; color: "#5a1616"
                                    implicitWidth: gbLbl.implicitWidth + 10
                                    Label { id: gbLbl; anchors.centerIn: parent; text: modelData.blocked + (pm.isRu ? " блок" : " BLK"); color: "#ffd0d0"; font.pixelSize: 9; font.bold: true }
                                }
                                MouseArea {
                                    anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                    onClicked: function(m) {
                                        if (m.modifiers & Qt.ControlModifier) {
                                            pm.copyToClipboard(modelData.domain)
                                            return
                                        }
                                        var next = Object.assign({}, root.expandedDomains)
                                        next[modelData.domain] = !isOpen
                                        root.expandedDomains = next
                                    }
                                }
                            }
                            Repeater {
                                model: isOpen ? modelData.items : []
                                delegate: Rectangle {
                                    Layout.fillWidth: true; height: 28; radius: 3
                                    color: pm.theme.surface || "#151517"
                                    RowLayout {
                                        anchors.fill: parent; anchors.leftMargin: 12; anchors.rightMargin: 10; spacing: 8
                                        Label { text: modelData.timeStr || "—"; color: pm.theme.textMuted || "#80828c"; font.pixelSize: 10; font.family: "monospace" }
                                        Label { text: modelData.app || "-"; color: pm.theme.textSecondary || "#cacaca"; font.pixelSize: 11; Layout.preferredWidth: 140; elide: Text.ElideRight }
                                        Label { text: (modelData.ip || "") + (modelData.port > 0 ? (":" + modelData.port) : ""); color: pm.theme.textMuted || "#80828c"; font.pixelSize: 10; font.family: "monospace"; Layout.fillWidth: true }
                                        Label {
                                            text: root.verdictLabel(modelData.verdict, modelData.tunneled)
                                            color: root.verdictFg(modelData.verdict, modelData.tunneled)
                                            font.pixelSize: 9; font.bold: true
                                        }
                                        Rectangle {
                                            height: 20; radius: 3; color: "#136734"; implicitWidth: grpAlLbl.implicitWidth + 12
                                            Label { id: grpAlLbl; anchors.centerIn: parent; text: pm.isRu ? "+ Разр." : "+ Allow"; color: "#ffffff"; font.pixelSize: 9 }
                                            MouseArea {
                                                anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                                onClicked: function(m) {
                                                    if (m.modifiers & Qt.ControlModifier) pm.allowOrBlockConnectionGlobal(modelData.connId, true)
                                                    else pm.allowOrBlockConnection(modelData.connId, true)
                                                }
                                            }
                                        }
                                        Rectangle {
                                            height: 20; radius: 3; color: "#7a1515"; implicitWidth: grpBlLbl.implicitWidth + 12
                                            Label { id: grpBlLbl; anchors.centerIn: parent; text: pm.isRu ? "- Блок" : "- Block"; color: "#ffffff"; font.pixelSize: 9 }
                                            MouseArea {
                                                anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                                onClicked: function(m) {
                                                    if (m.modifiers & Qt.ControlModifier) pm.allowOrBlockConnectionGlobal(modelData.connId, false)
                                                    else pm.allowOrBlockConnection(modelData.connId, false)
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // Rigid Locked Header Columns
                Rectangle {
                    visible: !root.groupByDomain
                    Layout.fillWidth: true
                    height: 30
                    color: pm.theme.surface || "#1b1b1e"
                    RowLayout {
                        anchors.fill: parent
                        anchors.leftMargin: 14; anchors.rightMargin: 14
                        spacing: 10
                        Label { text: ""; Layout.preferredWidth: 26; Layout.minimumWidth: 26; Layout.maximumWidth: 26 }
                        Label { text: pm.isRu ? "Время" : "Time"; color: "#76767e"; font.pixelSize: 10; font.bold: true; Layout.preferredWidth: 74; Layout.minimumWidth: 74; Layout.maximumWidth: 74 }
                        Label { text: pm.isRu ? "Адрес / Домен" : "Target / Domain"; color: "#76767e"; font.pixelSize: 10; font.bold: true; Layout.fillWidth: true; Layout.minimumWidth: 140 }
                        Label { text: "IP"; color: "#76767e"; font.pixelSize: 10; font.bold: true; Layout.preferredWidth: 126; Layout.minimumWidth: 126; Layout.maximumWidth: 126 }
                        Label { text: pm.isRu ? "Страна" : "Country"; color: "#76767e"; font.pixelSize: 10; font.bold: true; Layout.preferredWidth: 68; Layout.minimumWidth: 68; Layout.maximumWidth: 68 }
                        Label { text: pm.isRu ? "Приложение" : "Application"; color: "#76767e"; font.pixelSize: 10; font.bold: true; Layout.preferredWidth: 170; Layout.minimumWidth: 170; Layout.maximumWidth: 170 }
                        Label { text: pm.isRu ? "Порт" : "Port"; color: "#76767e"; font.pixelSize: 10; font.bold: true; Layout.preferredWidth: 92; Layout.minimumWidth: 92; Layout.maximumWidth: 92 }
                        Label { text: pm.isRu ? "Вердикт" : "Verdict"; color: "#76767e"; font.pixelSize: 10; font.bold: true; Layout.preferredWidth: 112; Layout.minimumWidth: 112; Layout.maximumWidth: 112 }
                        Label { text: pm.isRu ? "Трафик" : "Traffic"; color: "#76767e"; font.pixelSize: 10; font.bold: true; Layout.preferredWidth: 76; Layout.minimumWidth: 76; Layout.maximumWidth: 76; horizontalAlignment: Text.AlignRight }
                    }
                }

                ListView {
                    id: connListView
                    visible: !root.groupByDomain
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    clip: true
                    cacheBuffer: 1200
                    spacing: 1
                    model: pm.connectionsModel
                    ScrollBar.vertical: PmScrollBar {}
                    PmWheelHelper {}
                    Connections {
                        target: pm.connectionsModel
                        function onModelAboutToBeReset() {
                            if (!root.resetConnScroll) root.savedConnY = connListView.contentY
                        }
                        function onModelReset() {
                            if (root.resetConnScroll) {
                                root.resetConnScroll = false
                                connListView.contentY = connListView.originY
                            } else {
                                var y = root.savedConnY
                                Qt.callLater(function() {
                                    if (!connListView) return
                                    var oY = connListView.originY || 0
                                    var maxY = oY + Math.max(0, connListView.contentHeight - connListView.height)
                                    connListView.contentY = Math.max(oY, Math.min(maxY, y))
                                })
                            }
                        }
                    }

                    delegate: Rectangle {
                        id: rowItem
                        width: ListView.view.width
                        property bool expanded: root.expandedId === model.connId
                        property bool isBlock: model.verdict === "block" || model.verdict === "drop" || model.verdict === "failed"
                        property bool isAsk: model.verdict === "ask"
                        property bool isXray: !!model.tunneled || model.verdict === "tunneled"
                        height: expanded ? Math.max(176, rowCol.implicitHeight + 12) : 34
                        color: expanded ? (pm.theme.cardHover || "#232328") : (rowMa.containsMouse ? (pm.theme.cardHover || "#202024") : (index % 2 === 0 ? (pm.theme.card || "#18181b") : (pm.theme.surfaceAlt || "#151517")))

                        MouseArea {
                            id: rowMa
                            z: -1
                            anchors.fill: parent
                            hoverEnabled: true
                            cursorShape: Qt.PointingHandCursor
                            onClicked: function(m) {
                                if (m.modifiers & Qt.ControlModifier) {
                                    pm.copyToClipboard(model.domain || model.target || model.ip || "")
                                    return
                                }
                                root.expandedId = (root.expandedId === model.connId) ? "" : model.connId
                            }
                        }

                        ColumnLayout {
                            id: rowCol
                            anchors.left: parent.left; anchors.right: parent.right
                            anchors.top: parent.top
                            anchors.leftMargin: 14; anchors.rightMargin: 14
                            anchors.topMargin: 6; anchors.bottomMargin: 6
                            spacing: 8

                            RowLayout {
                                Layout.fillWidth: true
                                spacing: 10

                                // Fixed Col 1: Status + Direction (26px)
                                Item {
                                    Layout.preferredWidth: 26; Layout.minimumWidth: 26; Layout.maximumWidth: 26
                                    height: 20
                                    Row {
                                        anchors.verticalCenter: parent.verticalCenter
                                        spacing: 5
                                        Rectangle {
                                            width: 8; height: 8; radius: 4; anchors.verticalCenter: parent.verticalCenter
                                            color: root.verdictFg(model.verdict, isXray)
                                        }
                                        Label {
                                            text: model.direction === "inbound" ? "↙" : "↗"
                                            color: "#76767e"; font.pixelSize: 10
                                        }
                                    }
                                    MouseArea { id: dirMa; anchors.fill: parent; hoverEnabled: true; acceptedButtons: Qt.NoButton }
                                    ToolTip.visible: dirMa.containsMouse
                                    ToolTip.text: model.direction === "inbound"
                                                  ? (pm.isRu ? "Входящее соединение (из сети на этот ПК)" : "Inbound connection")
                                                  : (pm.isRu ? "Исходящее соединение (с этого ПК)" : "Outbound connection")
                                    ToolTip.delay: 250
                                }

                                // Fixed Col 2: Connection Time (74px)
                                Item {
                                    Layout.preferredWidth: 74; Layout.minimumWidth: 74; Layout.maximumWidth: 74
                                    height: 20
                                    Label {
                                        anchors.fill: parent
                                        verticalAlignment: Text.AlignVCenter
                                        text: model.timeStr || "—"
                                        color: "#80828c"; font.pixelSize: 11; font.family: "monospace"
                                        elide: Text.ElideRight
                                    }
                                    MouseArea {
                                        id: monTimeMa
                                        anchors.fill: parent
                                        hoverEnabled: true
                                        acceptedButtons: Qt.NoButton
                                    }
                                    ToolTip.visible: monTimeMa.containsMouse && (model.fullTimeStr || "") !== "—"
                                    ToolTip.text: model.fullTimeStr || ""
                                    ToolTip.delay: 250
                                }

                                // Flex Col 3: Domain / Target
                                Label {
                                    text: model.target || "-"
                                    color: "#ffffff"; font.pixelSize: 12
                                    elide: Text.ElideRight
                                    Layout.fillWidth: true
                                    Layout.minimumWidth: 140
                                }

                                // Fixed Col 3: IP Address (126px)
                                Label {
                                    text: model.ip || "-"
                                    color: "#80828c"; font.pixelSize: 11; font.family: "monospace"
                                    elide: Text.ElideRight
                                    Layout.preferredWidth: 126; Layout.minimumWidth: 126; Layout.maximumWidth: 126
                                }

                                // Fixed Col 4: Country Flag + ISO (68px)
                                RowLayout {
                                    Layout.preferredWidth: 68; Layout.minimumWidth: 68; Layout.maximumWidth: 68
                                    spacing: 5
                                    FlagBadge {
                                        visible: (model.country || "") !== ""
                                        code: model.country || ""
                                        badgeWidth: 18; badgeHeight: 12
                                    }
                                    Label {
                                        text: model.country || "-"
                                        color: "#cacaca"; font.pixelSize: 10; font.family: "monospace"
                                        elide: Text.ElideRight
                                        Layout.fillWidth: true
                                    }
                                }

                                // Fixed Col 5: Application Name (170px)
                                Item {
                                    Layout.preferredWidth: 170; Layout.minimumWidth: 170; Layout.maximumWidth: 170
                                    height: 20
                                    Label {
                                        anchors.fill: parent
                                        verticalAlignment: Text.AlignVCenter
                                        text: model.app || "-"
                                        color: appJumpMa.containsMouse && model.profileKey !== "" ? "#4e97fa" : "#cacaca"
                                        font.pixelSize: 12; font.underline: appJumpMa.containsMouse && model.profileKey !== ""
                                        elide: Text.ElideRight
                                    }
                                    MouseArea {
                                        id: appJumpMa
                                        anchors.fill: parent; hoverEnabled: true
                                        enabled: (model.profileKey || "") !== ""
                                        cursorShape: enabled ? Qt.PointingHandCursor : Qt.ArrowCursor
                                        onClicked: if (model.profileKey) root.openApp(model.profileKey)
                                    }
                                }

                                // Fixed Col 6: Proto:Port (92px)
                                Label {
                                    text: (model.proto || "") + (model.port > 0 ? (":" + model.port) : "")
                                    color: "#8a8a94"; font.pixelSize: 11; font.family: "monospace"
                                    elide: Text.ElideRight
                                    Layout.preferredWidth: 92; Layout.minimumWidth: 92; Layout.maximumWidth: 92
                                }

                                // Fixed Col 7: Verdict / Route Badge (112px)
                                Row {
                                    Layout.preferredWidth: 112; Layout.minimumWidth: 112; Layout.maximumWidth: 112
                                    spacing: 4
                                    Rectangle {
                                        height: 18; radius: 3
                                        width: Math.min(112, vBadgeLbl.implicitWidth + 12)
                                        color: root.verdictBg(model.verdict, isXray)
                                        Label {
                                            id: vBadgeLbl
                                            anchors.centerIn: parent
                                            text: root.verdictLabel(model.verdict, isXray)
                                            color: root.verdictFg(model.verdict, isXray)
                                            font.pixelSize: 9; font.bold: true
                                        }
                                    }
                                    Rectangle {
                                        visible: isXray && isBlock
                                        height: 18; width: 42; radius: 3; color: "#3d1414"
                                        Label { anchors.centerIn: parent; text: pm.isRu ? "БЛОК" : "BLK"; color: "#ff6b6b"; font.pixelSize: 9; font.bold: true }
                                    }
                                }

                                // Fixed Col 8: Traffic Bytes (76px)
                                Label {
                                    text: model.bytes || "0 B"
                                    color: "#9e9ea6"; font.pixelSize: 11
                                    Layout.preferredWidth: 76; Layout.minimumWidth: 76; Layout.maximumWidth: 76
                                    horizontalAlignment: Text.AlignRight
                                }
                            }

                            // Detailed Expanded Connection Card (matching official Portmaster client)
                            Rectangle {
                                visible: rowItem.expanded
                                Layout.fillWidth: true
                                implicitHeight: detailCol.implicitHeight + 18
                                radius: 6
                                color: "#14151a"
                                border.color: isBlock ? "#4a1c1c" : (isXray ? "#24436b" : "#282a34")

                                ColumnLayout {
                                    id: detailCol
                                    anchors.fill: parent
                                    anchors.margins: 10
                                    spacing: 10

                                    // 1. Verdict & Reason Banner
                                    RowLayout {
                                        Layout.fillWidth: true
                                        spacing: 8
                                        Rectangle {
                                            height: 20; radius: 4
                                            implicitWidth: dVerdictLbl.implicitWidth + 12
                                            color: root.verdictBg(model.verdict, isXray)
                                            Label {
                                                id: dVerdictLbl; anchors.centerIn: parent
                                                text: root.verdictLabel(model.verdict, isXray)
                                                color: root.verdictFg(model.verdict, isXray)
                                                font.pixelSize: 10; font.bold: true
                                            }
                                        }
                                        Label {
                                            Layout.fillWidth: true
                                            wrapMode: Text.WordWrap
                                            text: (model.reason || (pm.isRu ? "Разрешено политикой по умолчанию" : "Permitted by default policy"))
                                                  + (model.reasonOptionKey ? ("  [" + model.reasonOptionKey + "]") : "")
                                                  + (model.filterLists ? ((pm.isRu ? "  • Списки: " : "  • Lists: ") + model.filterLists) : "")
                                            color: "#d4d4dc"; font.pixelSize: 11
                                        }
                                    }

                                    // 2. 3-Column Technical Details Grid
                                    RowLayout {
                                        Layout.fillWidth: true
                                        spacing: 16

                                        // Col A: Destination & Network
                                        ColumnLayout {
                                            Layout.fillWidth: true; Layout.preferredWidth: 1; Layout.alignment: Qt.AlignTop
                                            spacing: 4
                                            Label { text: pm.isRu ? "НАЗНАЧЕНИЕ" : "DESTINATION"; color: "#6e7180"; font.pixelSize: 9; font.bold: true }
                                            Label {
                                                Layout.fillWidth: true; elide: Text.ElideRight; font.pixelSize: 11; color: "#ffffff"
                                                text: (pm.isRu ? "Домен: " : "Domain: ") + (model.domain || "—")
                                            }
                                            Label {
                                                Layout.fillWidth: true; elide: Text.ElideRight; font.pixelSize: 11; font.family: "monospace"; color: "#b8bac4"
                                                text: "IP: " + (model.ip || "—") + (model.port > 0 ? (":" + model.port) : "") + (model.ipVersion > 0 ? (" (IPv" + model.ipVersion + ")") : "")
                                            }
                                            Label {
                                                Layout.fillWidth: true; elide: Text.ElideRight; font.pixelSize: 11; color: "#9e9ea8"
                                                text: (pm.isRu ? "Протокол: " : "Protocol: ") + (model.proto || "—") + (model.connType ? (" / " + model.connType.toUpperCase()) : "") + (model.scope ? (" • " + root.scopeLabel(model.scope)) : "")
                                            }
                                            RowLayout {
                                                Layout.fillWidth: true; spacing: 6
                                                FlagBadge { visible: (model.country || "") !== ""; code: model.country || ""; badgeWidth: 16; badgeHeight: 11 }
                                                Label {
                                                    Layout.fillWidth: true; elide: Text.ElideRight; font.pixelSize: 11; color: "#9e9ea8"
                                                    text: (model.country || "—")
                                                          + (model.asn > 0 ? (" • AS" + model.asn) : "")
                                                          + (model.asOwner ? (" " + model.asOwner) : "")
                                                }
                                            }
                                        }

                                        // Col B: Source & Routing
                                        ColumnLayout {
                                            Layout.fillWidth: true; Layout.preferredWidth: 1; Layout.alignment: Qt.AlignTop
                                            spacing: 4
                                            Label { text: pm.isRu ? "ИСТОЧНИК И МАРШРУТ" : "SOURCE & ROUTE"; color: "#6e7180"; font.pixelSize: 9; font.bold: true }
                                            Label {
                                                Layout.fillWidth: true; elide: Text.ElideRight; font.pixelSize: 11; color: "#ffffff"
                                                text: (pm.isRu ? "Приложение: " : "App: ") + (model.app || "—") + (model.pid > 0 ? (" (PID " + model.pid + ")") : "")
                                            }
                                            Label {
                                                visible: (model.processPath || "") !== ""
                                                Layout.fillWidth: true; elide: Text.ElideMiddle; font.pixelSize: 10; font.family: "monospace"; color: "#8a8c96"
                                                text: model.processPath || ""
                                            }
                                            Label {
                                                Layout.fillWidth: true; elide: Text.ElideRight; font.pixelSize: 11; font.family: "monospace"; color: "#9e9ea8"
                                                text: (pm.isRu ? "Локальный: " : "Local: ") + (model.localIp || "—") + (model.localPort > 0 ? (":" + model.localPort) : "")
                                            }
                                            Label {
                                                Layout.fillWidth: true; elide: Text.ElideRight; font.pixelSize: 11; color: "#9e9ea8"
                                                text: (model.direction === "inbound" ? (pm.isRu ? "↙ Входящее" : "↙ Inbound") : (pm.isRu ? "↗ Исходящее" : "↗ Outbound"))
                                                      + " • " + (isXray ? "Xray VPN" : (pm.isRu ? "Прямое" : "Direct"))
                                                      + (model.encrypted ? (pm.isRu ? " • 🔒 TLS" : " • 🔒 Encrypted") : "")
                                            }
                                        }

                                        // Col C: Timing & Traffic
                                        ColumnLayout {
                                            Layout.fillWidth: true; Layout.preferredWidth: 1; Layout.alignment: Qt.AlignTop
                                            spacing: 4
                                            Label { text: pm.isRu ? "ВРЕМЯ И ТРАФИК" : "TIMING & TRAFFIC"; color: "#6e7180"; font.pixelSize: 9; font.bold: true }
                                            Label {
                                                Layout.fillWidth: true; elide: Text.ElideRight; font.pixelSize: 11
                                                color: model.active ? "#1de966" : "#9e9ea8"
                                                text: (model.active ? (pm.isRu ? "● Активно" : "● Active") : (pm.isRu ? "○ Завершено" : "○ Ended"))
                                                      + " • " + (model.durationStr || "—")
                                            }
                                            Label {
                                                Layout.fillWidth: true; elide: Text.ElideRight; font.pixelSize: 11; font.family: "monospace"; color: "#b8bac4"
                                                text: (pm.isRu ? "Начало: " : "Start: ") + (model.fullTimeStr || "—")
                                            }
                                            Label {
                                                visible: (model.endedTimeStr || "") !== ""
                                                Layout.fillWidth: true; elide: Text.ElideRight; font.pixelSize: 11; font.family: "monospace"; color: "#8a8c96"
                                                text: (pm.isRu ? "Конец: " : "End: ") + (model.endedTimeStr || "")
                                            }
                                            Label {
                                                Layout.fillWidth: true; elide: Text.ElideRight; font.pixelSize: 11; font.family: "monospace"; color: "#d4d4dc"
                                                text: "↓ " + (model.rxStr || "0 B") + "   ↑ " + (model.txStr || "0 B")
                                            }
                                        }
                                    }

                                    // 3. Action Buttons Bar
                                    RowLayout {
                                        Layout.fillWidth: true
                                        spacing: 8

                                        Label {
                                            Layout.fillWidth: true; elide: Text.ElideMiddle
                                            font.pixelSize: 10; font.family: "monospace"; color: "#5c5e6a"
                                            text: "ID: " + (model.connId || "—")
                                        }

                                        Rectangle {
                                            height: 24; radius: 4; color: "#22242c"; border.color: "#363846"
                                            implicitWidth: cpLbl.implicitWidth + 14
                                            Label { id: cpLbl; anchors.centerIn: parent; text: pm.isRu ? "Копировать цель" : "Copy Target"; color: "#cacaca"; font.pixelSize: 10 }
                                            MouseArea {
                                                anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                                onClicked: pm.copyToClipboard(model.domain || model.ip || "")
                                            }
                                        }
                                        Rectangle {
                                            visible: (model.profileKey || "") !== ""
                                            height: 24; radius: 4; color: "#202c40"; border.color: "#486898"
                                            implicitWidth: oaLbl.implicitWidth + 14
                                            Label { id: oaLbl; anchors.centerIn: parent; text: pm.isRu ? "Профиль прил." : "App Profile"; color: "#a5ccff"; font.pixelSize: 10 }
                                            MouseArea {
                                                anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                                onClicked: if (model.profileKey) root.openApp(model.profileKey)
                                            }
                                        }
                                        Rectangle {
                                            height: 24; radius: 4; color: "#136734"
                                            implicitWidth: alLbl.implicitWidth + 14
                                            Label { id: alLbl; anchors.centerIn: parent; text: pm.isRu ? "+ Правило прил." : "+ Permit App"; color: "#ffffff"; font.pixelSize: 10; font.bold: true }
                                            ToolTip.visible: alBtnMa.containsMouse; ToolTip.text: pm.isRu ? "Ctrl+Клик: глобальное правило" : "Ctrl+Click: Global rule"; ToolTip.delay: 300
                                            MouseArea {
                                                id: alBtnMa
                                                anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                                                onClicked: function(m) {
                                                    if (m.modifiers & Qt.ControlModifier) pm.allowOrBlockConnectionGlobal(model.connId, true)
                                                    else pm.allowOrBlockConnection(model.connId, true)
                                                }
                                            }
                                        }
                                        Rectangle {
                                            height: 24; radius: 4; color: "#7a1515"
                                            implicitWidth: blLbl.implicitWidth + 14
                                            Label { id: blLbl; anchors.centerIn: parent; text: pm.isRu ? "- Блок прил." : "- Block App"; color: "#ffffff"; font.pixelSize: 10; font.bold: true }
                                            ToolTip.visible: blBtnMa.containsMouse; ToolTip.text: pm.isRu ? "Ctrl+Клик: глобальное правило" : "Ctrl+Click: Global rule"; ToolTip.delay: 300
                                            MouseArea {
                                                id: blBtnMa
                                                anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                                                onClicked: function(m) {
                                                    if (m.modifiers & Qt.ControlModifier) pm.allowOrBlockConnectionGlobal(model.connId, false)
                                                    else pm.allowOrBlockConnection(model.connId, false)
                                                }
                                            }
                                        }
                                        Rectangle {
                                            height: 24; radius: 4; color: "#262834"; border.color: "#4e97fa"
                                            implicitWidth: glLbl.implicitWidth + 14
                                            Label { id: glLbl; anchors.centerIn: parent; text: pm.isRu ? "- Глобальный блок" : "- Global Block"; color: "#4e97fa"; font.pixelSize: 10; font.bold: true }
                                            MouseArea {
                                                anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                                onClicked: {
                                                    var pat = model.domain !== "" ? ("- ." + model.domain) : ("- " + model.ip)
                                                    pm.promoteRuleToGlobal("filter/endpoints", pat)
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    Label {
                        anchors.centerIn: parent
                        visible: pm.connectionsModel.count === 0
                        text: pm.isRu ? "Сетевая активность по фильтру не найдена." : "No matching network connections."
                        color: "#76767e"; font.pixelSize: 13
                    }
                }

                // Pagination & Entries Per Page Footer
                Rectangle {
                    Layout.fillWidth: true
                    height: 30
                    color: pm.theme.surface || "#1b1b1e"
                    border.color: pm.theme.border || "#242428"
                    RowLayout {
                        anchors.fill: parent
                        anchors.leftMargin: 12; anchors.rightMargin: 12
                        spacing: 8

                        Label {
                            text: pm.isRu ? "Записей на стр.:" : "Per page:"
                            color: pm.theme.textMuted || "#888894"; font.pixelSize: 10
                        }
                        Repeater {
                            model: [25, 50, 100, 200, 0]
                            delegate: Rectangle {
                                height: 20; radius: 3
                                implicitWidth: ppLbl.implicitWidth + 10
                                color: pm.entriesPerPage === modelData ? (pm.theme.accentBg || "#1c3354") : (pm.theme.card || "#1d1d20")
                                border.color: pm.entriesPerPage === modelData ? (pm.theme.accent || "#4e97fa") : (pm.theme.border || "#2c2c32")
                                Label {
                                    id: ppLbl; anchors.centerIn: parent
                                    text: modelData === 0 ? (pm.isRu ? "Все" : "All") : String(modelData)
                                    color: pm.entriesPerPage === modelData ? (pm.theme.textPrimary || "#ffffff") : (pm.theme.textMuted || "#888894")
                                    font.pixelSize: 9; font.bold: pm.entriesPerPage === modelData
                                }
                                MouseArea {
                                    anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                    onClicked: pm.setEntriesPerPage(modelData)
                                }
                            }
                        }

                        Item { Layout.fillWidth: true }

                        Rectangle {
                            height: 20; width: 24; radius: 3
                            color: pm.theme.card || "#1d1d20"; border.color: pm.theme.border || "#2c2c32"
                            opacity: pm.connectionsModel.page > 1 ? 1.0 : 0.4
                            Label { anchors.centerIn: parent; text: "‹"; color: pm.theme.textPrimary || "#ffffff"; font.pixelSize: 12; font.bold: true }
                            MouseArea {
                                anchors.fill: parent; enabled: pm.connectionsModel.page > 1
                                cursorShape: enabled ? Qt.PointingHandCursor : Qt.ArrowCursor
                                onClicked: pm.connectionsModel.prevPage()
                            }
                        }
                        Label {
                            text: pm.connectionsModel.page + " / " + pm.connectionsModel.totalPages
                            color: pm.theme.textSecondary || "#ababab"; font.pixelSize: 10; font.family: "monospace"
                        }
                        Rectangle {
                            height: 20; width: 24; radius: 3
                            color: pm.theme.card || "#1d1d20"; border.color: pm.theme.border || "#2c2c32"
                            opacity: pm.connectionsModel.page < pm.connectionsModel.totalPages ? 1.0 : 0.4
                            Label { anchors.centerIn: parent; text: "›"; color: pm.theme.textPrimary || "#ffffff"; font.pixelSize: 12; font.bold: true }
                            MouseArea {
                                anchors.fill: parent; enabled: pm.connectionsModel.page < pm.connectionsModel.totalPages
                                cursorShape: enabled ? Qt.PointingHandCursor : Qt.ArrowCursor
                                onClicked: pm.connectionsModel.nextPage()
                            }
                        }
                    }
                }
            }
        }
    }
}
