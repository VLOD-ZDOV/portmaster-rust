import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

Item {
    id: root
    signal openMonitorPreset(bool internetOnly, string verdict, string query)
    signal openAppsActive()
    signal openApp(string key)
    signal openXray()
    signal openSettingSub(string sub)
    signal openChartDetail(string title)

    property string hoveredCountry: ""
    property var cachedWorld: []
    property string lastDashMapSig: ""
    property bool analyticsWindow30m: false
    property bool analyticsBytesMode: false

    function activeWin() { return !Window.window || Window.window.visible }

    function syncDashMap(force) {
        if (!root.visible || !activeWin()) return
        var ccList = pm.connCountriesSummary || []
        var sig = ""
        for (var i = 0; i < ccList.length; i++) sig += (ccList[i].code || "") + ","
        if (!force && sig === root.lastDashMapSig) return
        root.lastDashMapSig = sig
        dashMapCanvas.requestPaint()
    }

    function boolSetting(key, fallback) {
        var list = pm.settingsList || []
        for (var i = 0; i < list.length; i++) {
            if (list[i].key === key) return !!list[i].boolVal
        }
        return fallback
    }

    Connections {
        target: pm
        function onWorldMapReady() {
            root.cachedWorld = pm.worldCountries || []
            root.syncDashMap(true)
        }
        function onConnectionsChanged() { root.syncDashMap(false) }
        function onXrayChanged() { root.syncDashMap(false) }
    }
    onVisibleChanged: if (visible) { root.syncDashMap(true); if (root.hoveredCountry !== "") dashMapHover.requestPaint() }
    onHoveredCountryChanged: if (root.visible && activeWin()) dashMapHover.requestPaint()

    Flickable {
        id: dashScroll
        anchors.fill: parent
        contentWidth: width
        contentHeight: dashCol.implicitHeight + 40
        boundsBehavior: Flickable.StopAtBounds
        clip: true
        ScrollBar.vertical: PmScrollBar {}

        ColumnLayout {
            id: dashCol
            width: dashScroll.width - 48
            x: 24; y: 20
            spacing: 16

            // 1. Header Bar + Xray Gateway Quick Controls
            RowLayout {
                Layout.fillWidth: true
                spacing: 14

                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 2
                    Label {
                        text: pm.isRu ? "Панель управления" : "Dashboard"
                        color: "#ffffff"
                        font.pixelSize: 22
                        font.bold: true
                    }
                    Label {
                        text: pm.isRu
                              ? "Быстрые переключатели защиты, статистика активности и география подключений"
                              : "Quick protection switches, activity summary, and connection geography"
                        color: "#8e8e98"
                        font.pixelSize: 12
                    }
                }

                // Xray Status Pill
                RowLayout {
                    spacing: 10
                    ColumnLayout {
                        spacing: 1
                        RowLayout {
                            Layout.alignment: Qt.AlignRight
                            spacing: 6
                            Rectangle {
                                width: 8; height: 8; radius: 4
                                color: pm.xrayStatus.connected ? "#1de966" : "#76767e"
                            }
                            Label {
                                text: pm.xrayStatus.connected
                                      ? (pm.isRu ? "Xray: Подключен" : "Xray: Connected")
                                      : (pm.isRu ? "Xray: Отключен" : "Xray: Disconnected")
                                color: pm.xrayStatus.connected ? "#1de966" : "#ababab"
                                font.pixelSize: 12; font.bold: true
                            }
                        }
                        RowLayout {
                            Layout.alignment: Qt.AlignRight
                            spacing: 6
                            visible: !!pm.xrayStatus.connected
                            FlagBadge {
                                visible: (pm.xrayStatus.exitCountry || "") !== ""
                                code: pm.xrayStatus.exitCountry || ""
                                badgeWidth: 18; badgeHeight: 12
                            }
                            Label {
                                text: (pm.xrayStatus.nodeName || "") + ((pm.xrayStatus.exitIp || "") !== "" ? (" • " + pm.xrayStatus.exitIp) : "")
                                color: "#9e9ea6"; font.pixelSize: 11
                            }
                        }
                    }

                    Rectangle {
                        height: 30; radius: 4
                        color: pm.xrayStatus.connected ? "#7a1515" : "#154428"
                        border.color: pm.xrayStatus.connected ? "#e01d1d" : "#1de966"
                        implicitWidth: xBtnLbl.implicitWidth + 20
                        Label {
                            id: xBtnLbl; anchors.centerIn: parent
                            text: pm.xrayStatus.connected ? pm.t("xray.disconnect", pm.lang) : pm.t("xray.connect", pm.lang)
                            color: "#ffffff"; font.pixelSize: 11; font.bold: true
                        }
                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: pm.toggleXrayConnect() }
                    }

                    Rectangle {
                        height: 30; radius: 4; color: "#22242c"; border.color: "#363846"
                        implicitWidth: mngLbl.implicitWidth + 18
                        Label { id: mngLbl; anchors.centerIn: parent; text: pm.isRu ? "Карта Xray →" : "Xray Map →"; color: "#89b7ff"; font.pixelSize: 11; font.bold: true }
                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.openXray() }
                    }
                }
            }

            // 1b. Quick Protection Scenarios & Self-Test Strip
            Rectangle {
                Layout.fillWidth: true
                implicitHeight: scRow.implicitHeight + 20
                radius: 8
                color: "#18181c"
                border.color: "#28282f"

                RowLayout {
                    id: scRow
                    anchors.fill: parent
                    anchors.margins: 10
                    spacing: 8

                    Label {
                        text: pm.isRu ? "Сценарии:" : "Scenarios:"
                        color: "#9e9ea6"; font.pixelSize: 11; font.bold: true
                    }

                    Repeater {
                        model: pm.scenarios
                        delegate: Rectangle {
                            height: 28; radius: 5
                            color: !!modelData.active ? "#1f3557" : "#222328"
                            border.color: !!modelData.active ? "#4e97fa" : "#32343d"
                            implicitWidth: scLbl.implicitWidth + 18
                            Label {
                                id: scLbl; anchors.centerIn: parent
                                text: pm.isRu ? (modelData.nameRu || modelData.nameEn) : (modelData.nameEn || modelData.id)
                                color: !!modelData.active ? "#ffffff" : "#cacaca"
                                font.pixelSize: 11; font.bold: !!modelData.active
                            }
                            MouseArea {
                                anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                onClicked: pm.applyScenario(modelData.id)
                            }
                        }
                    }

                    Item { Layout.fillWidth: true }

                    // Live Throughput Indicator
                    Rectangle {
                        height: 28; radius: 5; color: "#151820"; border.color: "#283044"
                        implicitWidth: spdRow.implicitWidth + 16
                        Row {
                            id: spdRow; anchors.centerIn: parent; spacing: 8
                            Label { text: "↓ " + (pm.liveRxSpeedStr || "0 B/s"); color: "#1de966"; font.pixelSize: 11; font.family: "monospace"; font.bold: true }
                            Label { text: "↑ " + (pm.liveTxSpeedStr || "0 B/s"); color: "#60a5fa"; font.pixelSize: 11; font.family: "monospace"; font.bold: true }
                        }
                    }

                    Rectangle {
                        height: 28; radius: 5; color: "#173b66"; border.color: "#4e97fa"
                        implicitWidth: wizBtnLbl.implicitWidth + 16
                        Label { id: wizBtnLbl; anchors.centerIn: parent; text: pm.isRu ? "✨ Мастер настройки" : "✨ Quick Setup"; color: "#ffffff"; font.pixelSize: 11; font.bold: true }
                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: quickSetupModal.openWizard() }
                    }

                    Label {
                        visible: !!(pm.selfTestReport && pm.selfTestReport.externalIp)
                        color: (pm.selfTestReport && pm.selfTestReport.grade === "protected") ? "#3df57f" : "#fbbf24"
                        font.pixelSize: 11; font.family: "monospace"
                        text: {
                            var r = pm.selfTestReport || {}
                            var yt = r.youtubeOk ? ("YT " + (r.youtubeMs || 0) + "ms") : "YT ERR"
                            var dc = r.discordOk ? ("DC " + (r.discordMs || 0) + "ms") : "DC ERR"
                            return (r.externalIp || "—") + " (" + (r.countryCode || "?") + ") • " + yt + " • " + dc
                        }
                    }

                    Rectangle {
                        height: 28; radius: 5
                        color: pm.selfTestBusy ? "#2c2c34" : "#4e97fa"
                        implicitWidth: stLbl.implicitWidth + 18
                        Label {
                            id: stLbl; anchors.centerIn: parent
                            text: pm.selfTestBusy
                                  ? (pm.isRu ? "Проверка..." : "Checking...")
                                  : (pm.isRu ? "Проверить защиту" : "Self-Test")
                            color: "#ffffff"; font.pixelSize: 11; font.bold: true
                        }
                        MouseArea {
                            anchors.fill: parent; enabled: !pm.selfTestBusy; cursorShape: Qt.PointingHandCursor
                            onClicked: pm.runSelfTest()
                        }
                    }
                }
            }

            // 2. Features & Quick Switches Grid
            Label {
                text: pm.isRu ? "ФУНКЦИИ И ПЕРЕКЛЮЧАТЕЛИ ЗАЩИТЫ" : "PROTECTION FEATURES & SWITCHES"
                color: "#888890"; font.pixelSize: 10; font.bold: true
            }

            GridLayout {
                Layout.fillWidth: true
                columns: Math.max(2, Math.floor((parent.width + 10) / 275))
                columnSpacing: 10
                rowSpacing: 10

                component DashFeatureCard: Rectangle {
                    id: fCard
                    property string title: ""
                    property string subtitle: ""
                    property string accent: "#4e97fa"
                    property bool active: false
                    property bool hasToggle: true
                    signal toggled(bool checked)
                    signal cardClicked()

                    Layout.fillWidth: true
                    height: 76
                    radius: 6
                    color: cardMa.containsMouse ? "#212228" : "#1b1b1f"
                    border.color: active ? accent : "#2a2a32"

                    RowLayout {
                        anchors.fill: parent
                        anchors.margins: 12
                        spacing: 10

                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: 3
                            Label { text: fCard.title; color: "#ffffff"; font.pixelSize: 12; font.bold: true; elide: Text.ElideRight; Layout.fillWidth: true }
                            Label { text: fCard.subtitle; color: "#8e8e98"; font.pixelSize: 10; elide: Text.ElideRight; Layout.fillWidth: true }
                        }

                        PmSwitch {
                            visible: fCard.hasToggle
                            checked: fCard.active
                            onToggled: fCard.toggled(checked)
                        }
                    }
                    MouseArea {
                        id: cardMa
                        z: -1
                        anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                        onClicked: fCard.cardClicked()
                    }
                }

                DashFeatureCard {
                    title: pm.isRu ? "Xray VPN для всех приложений" : "Xray VPN Global Routing"
                    subtitle: pm.globalVpn ? (pm.isRu ? "Всё идёт через туннель по умолч." : "Routing all apps by default") : (pm.isRu ? "Выборочно по приложениям" : "Selective per-app routing")
                    active: pm.globalVpn
                    accent: "#1de966"
                    onToggled: function(ch) { pm.updateSetting("spn/use", ch) }
                    onCardClicked: root.openXray()
                }

                DashFeatureCard {
                    title: pm.isRu ? "Только защищённый DNS" : "Secure DNS Only (DoT/DoH)"
                    subtitle: pm.dnsSummary
                    active: pm.dnsNoInsecure
                    accent: "#4e97fa"
                    onToggled: function(ch) { pm.updateSetting("dns/noInsecureProtocols", ch) }
                    onCardClicked: root.openSettingSub("network")
                }

                DashFeatureCard {
                    title: pm.isRu ? "Блокировать входящие" : "Block Inbound Connections"
                    subtitle: pm.isRu ? "Скрывает незапрошенные порты" : "Blocks unsolicited inbound traffic"
                    active: pm.blockInbound
                    accent: "#4e97fa"
                    onToggled: function(ch) { pm.updateSetting("filter/blockInbound", ch) }
                    onCardClicked: root.openSettingSub("network")
                }

                DashFeatureCard {
                    title: pm.isRu ? "История соединений" : "Network Activity History"
                    subtitle: pm.isRu ? "Сохранение истории в SQLite БД" : "Persist connection history in SQLite"
                    active: pm.historyEnabled
                    accent: "#1de966"
                    onToggled: function(ch) { pm.updateSetting("history/enable", ch) }
                    onCardClicked: root.openMonitorPreset(false, "all", "")
                }

                DashFeatureCard {
                    title: pm.isRu ? "Блокировать весь Интернет" : "Force Block Internet"
                    subtitle: pm.blockInternet ? (pm.isRu ? "Аварийный рубильник ВКЛ" : "Kill-switch active") : (pm.isRu ? "Выход в интернет разрешён" : "Internet access allowed")
                    active: pm.blockInternet
                    accent: "#e01d1d"
                    onToggled: function(ch) { pm.updateSetting("filter/blockInternet", ch) }
                    onCardClicked: root.openSettingSub("network")
                }

                DashFeatureCard {
                    title: pm.isRu ? "Блокировать LAN и P2P" : "Block LAN Traffic"
                    subtitle: pm.isRu ? "Изоляция локальной подсети" : "Isolate local subnet access"
                    active: pm.blockLan
                    accent: "#e9d81d"
                    onToggled: function(ch) { pm.updateSetting("filter/blockLAN", ch) }
                    onCardClicked: root.openSettingSub("network")
                }
            }

            // 3. Recent Activity Clickable Mini Stats (1:1 Angular Dashboard!)
            Label {
                text: pm.isRu ? "НЕДАВНЯЯ АКТИВНОСТЬ (НАЖМИТЕ ДЛЯ ПЕРЕХОДА К ФИЛЬТРУ)" : "RECENT ACTIVITY (CLICK TO FILTER MONITOR)"
                color: "#888890"; font.pixelSize: 10; font.bold: true
            }

            RowLayout {
                Layout.fillWidth: true
                spacing: 10

                component MiniStatCard: Rectangle {
                    property string label: ""
                    property string val: "0"
                    property string hint: ""
                    property string accent: "#ffffff"
                    signal statClicked()

                    Layout.fillWidth: true
                    height: 82
                    radius: 6
                    color: msMa.containsMouse ? "#23252d" : "#1b1b1f"
                    border.color: msMa.containsMouse ? accent : "#282830"

                    ColumnLayout {
                        anchors.fill: parent
                        anchors.margins: 12
                        spacing: 3
                        Label { text: label; color: "#9e9ea6"; font.pixelSize: 10; elide: Text.ElideRight; Layout.fillWidth: true }
                        Label { text: val; color: accent; font.pixelSize: 22; font.bold: true }
                        Label { visible: hint !== ""; text: hint; color: "#686e7a"; font.pixelSize: 9; elide: Text.ElideRight; Layout.fillWidth: true }
                    }
                    MouseArea {
                        id: msMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                        onClicked: parent.statClicked()
                    }
                }

                MiniStatCard {
                    label: pm.isRu ? "Заблокировано (Инет / Всего)" : "Blocked (Internet / Total)"
                    val: pm.connInternetBlockedTotal + " / " + pm.connBlockedTotal
                    hint: pm.isRu ? "Открыть: Интернет + Блок" : "Open: Internet + Blocked"
                    accent: "#f03c3c"
                    onStatClicked: root.openMonitorPreset(true, "block", "")
                }

                MiniStatCard {
                    label: pm.isRu ? "Активные соединения" : "Active Connections"
                    val: "" + pm.connActiveTotal
                    hint: pm.isRu ? "Открыть монитор" : "Open network monitor"
                    accent: "#1de966"
                    onStatClicked: root.openMonitorPreset(false, "all", "")
                }

                MiniStatCard {
                    label: pm.isRu ? "Активные приложения" : "Active Apps"
                    val: "" + pm.activeAppsCount
                    hint: pm.isRu ? "Фильтр активных программ" : "View active apps"
                    accent: "#4e97fa"
                    onStatClicked: root.openAppsActive()
                }

                MiniStatCard {
                    label: pm.isRu ? "Туннель Xray (соединений)" : "Tunneled via Xray"
                    val: "" + pm.connTunneledTotal
                    hint: pm.isRu ? "Показать трафик Xray" : "Filter Xray traffic"
                    accent: "#4e97fa"
                    onStatClicked: root.openMonitorPreset(false, "xray", "")
                }

                MiniStatCard {
                    label: pm.isRu ? "Объём (Получено / Отдано)" : "Traffic (RX / TX)"
                    val: pm.connRxStr
                    hint: "↑ " + pm.connTxStr
                    accent: "#9fd0ff"
                    onStatClicked: root.openMonitorPreset(false, "all", "")
                }
            }

            // 4. Activity Graph Card (Green Allowed / Red Blocked or Traffic RX/TX Data)
            Rectangle {
                visible: !pm.hideGraphs
                Layout.fillWidth: true
                height: 174
                radius: 6
                color: pm.theme.surface || "#18191d"
                border.color: pm.theme.border || "#272932"

                ColumnLayout {
                    anchors.fill: parent
                    anchors.margins: 12
                    spacing: 6

                    PmChartHeader {
                        title: pm.isRu
                               ? (pm.chartDataMode ? "График трафика по времени (RX / TX)" : "График активности: Разрешённые и Заблокированные соединения")
                               : (pm.chartDataMode ? "Traffic Volume Timeline (RX / TX)" : "Activity Graph: Permitted & Blocked Connections")
                        showInternetToggle: true
                        internetOnly: pm.dashboardChartInternetOnly
                        onToggleInternet: pm.setDashboardChartInternetOnly(!pm.dashboardChartInternetOnly)
                        okCount: pm.dashboardChartInternetOnly ? pm.connInetAllowedTotal : pm.connAllowedTotal
                        blockedCount: pm.dashboardChartInternetOnly ? pm.connInetBlockedTotal : pm.connBlockedTotal
                        rxStr: pm.dashboardChartInternetOnly ? pm.connInetRxStr : pm.connRxStr
                        txStr: pm.dashboardChartInternetOnly ? pm.connInetTxStr : pm.connTxStr
                    }

                    ConnChartCanvas {
                        Layout.fillWidth: true
                        Layout.fillHeight: true
                        showAxes: true
                        dataMode: pm.chartDataMode
                        bins: pm.connChartBins
                        onChartClicked: root.openChartDetail(pm.isRu ? "Обзор — детализация графика" : "Dashboard — Chart Details")
                    }
                }
            }

            // 4b. Visual Attempt & Kernel Pre-Handshake Analytics (Attempted vs Actual)
            Rectangle {
                id: analyticsCard
                Layout.fillWidth: true
                implicitHeight: analyticsCol.implicitHeight + 28
                radius: 8
                color: pm.theme.surface || "#18191d"
                border.color: pm.theme.border || "#272932"

                property var an: pm.networkAnalytics || ({})
                property var totals: an.totals || ({})
                property var funnel: an.funnel || ({})
                property var ebpf: an.ebpf || ({})
                property var noisyApps: an.apps || []

                ColumnLayout {
                    id: analyticsCol
                    anchors.fill: parent
                    anchors.margins: 14
                    spacing: 12

                    // Header + eBPF Kernel Pre-Handshake Status & Controls
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 10

                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: 2
                            Label {
                                text: pm.isRu
                                      ? "Скрытая активность: Попытки и заблокированный трафик"
                                      : "Hidden Activity: Blocked Attempts & Prevented Traffic"
                                color: "#ffffff"
                                font.pixelSize: 13
                                font.bold: true
                            }
                            Label {
                                text: pm.isRu
                                      ? "Сколько раз программы пытались выйти в сеть и сколько данных фаервол не выпустил наружу"
                                      : "How often apps tried to reach the network and how much data was stopped before leaving"
                                color: "#8e8e98"
                                font.pixelSize: 11
                            }
                        }

                        // Live eBPF / Kernel Hook Status Badge
                        Rectangle {
                            height: 26; radius: 5
                            color: analyticsCard.ebpf.active ? "#133322" : "#22242c"
                            border.color: analyticsCard.ebpf.active ? "#1de966" : "#3a3d4a"
                            implicitWidth: ebpfPillRow.implicitWidth + 16
                            RowLayout {
                                id: ebpfPillRow; anchors.centerIn: parent; spacing: 6
                                Rectangle {
                                    width: 7; height: 7; radius: 4
                                    color: analyticsCard.ebpf.active ? "#1de966" : "#f59e0b"
                                }
                                Label {
                                    text: {
                                        var e = analyticsCard.ebpf || {}
                                        var aborts = (Number(e.connectBlocked) || 0) + (Number(e.sendmsgBlocked) || 0)
                                        if (e.active) {
                                            return (pm.isRu ? "Обрыв в ядре (eBPF): активно" : "Kernel Pre-Handshake (eBPF): Active")
                                                   + " • " + aborts + (pm.isRu ? " обрывов" : " aborts")
                                        }
                                        return (pm.isRu ? "Фильтр: " : "Filter: ") + (e.mode || "NFQUEUE")
                                               + (e.reason ? (" (" + e.reason + ")") : "")
                                    }
                                    color: analyticsCard.ebpf.active ? "#86efac" : "#cacad2"
                                    font.pixelSize: 10; font.bold: true
                                    elide: Text.ElideRight
                                    Layout.maximumWidth: 360
                                }
                            }
                        }

                        RowLayout {
                            spacing: 6
                            Label {
                                text: "eBPF"
                                color: "#9e9ea6"; font.pixelSize: 10; font.bold: true
                            }
                            PmSwitch {
                                checked: analyticsCard.ebpf.enabledSetting !== undefined ? !!analyticsCard.ebpf.enabledSetting : true
                                onToggled: function(ch) { pm.setEbpfPreHandshake(ch) }
                            }
                        }

                        Rectangle {
                            height: 26; radius: 5; color: rstAnMa.containsMouse ? "#2e2226" : "#22232a"; border.color: "#343642"
                            implicitWidth: rstAnLbl.implicitWidth + 14
                            Label { id: rstAnLbl; anchors.centerIn: parent; text: pm.isRu ? "Сброс" : "Reset"; color: "#cacad2"; font.pixelSize: 10; font.bold: true }
                            MouseArea {
                                id: rstAnMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                                onClicked: pm.resetNetworkAnalytics()
                            }
                        }
                    }

                    // 4-Stage Interception Funnel Proportional Bar
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 6

                        Rectangle {
                            Layout.fillWidth: true
                            height: 10
                            radius: 5
                            color: "#22242c"
                            clip: true

                            property real fTotal: Math.max(1, Number(analyticsCard.funnel.totalAttempts) || 0)
                            property real fDns: (Number(analyticsCard.funnel.dnsBlocked) || 0) / fTotal
                            property real fKern: (Number(analyticsCard.funnel.kernelPreHandshakeBlocked) || 0) / fTotal
                            property real fSyn: ((Number(analyticsCard.funnel.handshakeSynBlocked) || 0)
                                                 + (Number(analyticsCard.funnel.activeBlocked) || 0)) / fTotal
                            property real fUdp: ((Number(analyticsCard.funnel.udpBlocked) || 0)
                                                 + (Number(analyticsCard.funnel.inspectBlocked) || 0)) / fTotal
                            property real fOk: (Number(analyticsCard.funnel.allowedAttempts) || 0) / fTotal

                            Row {
                                anchors.fill: parent
                                Rectangle { height: parent.height; width: parent.width * parent.parent.fDns; color: "#a78bfa" }
                                Rectangle { height: parent.height; width: parent.width * parent.parent.fKern; color: "#e01d1d" }
                                Rectangle { height: parent.height; width: parent.width * parent.parent.fSyn; color: "#f97316" }
                                Rectangle { height: parent.height; width: parent.width * parent.parent.fUdp; color: "#f59e0b" }
                                Rectangle { height: parent.height; width: parent.width * parent.parent.fOk; color: "#1de966" }
                            }
                        }

                        // 4 Funnel Stage KPI Cards
                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 8

                            component FunnelCard: Rectangle {
                                property string title: ""
                                property string val: "0"
                                property string sub: ""
                                property string accent: "#ffffff"
                                Layout.fillWidth: true
                                height: 64
                                radius: 6
                                color: "#131418"
                                border.color: "#252730"
                                Row {
                                    anchors.left: parent.left; anchors.top: parent.top; anchors.bottom: parent.bottom
                                    width: 3
                                    Rectangle { width: 3; height: parent.height; radius: 2; color: accent }
                                }
                                ColumnLayout {
                                    anchors.fill: parent; anchors.leftMargin: 12; anchors.rightMargin: 10; anchors.topMargin: 8; anchors.bottomMargin: 8
                                    spacing: 1
                                    Label { text: title; color: "#9a9ca8"; font.pixelSize: 10; elide: Text.ElideRight; Layout.fillWidth: true }
                                    Label { text: val; color: accent; font.pixelSize: 17; font.bold: true; font.family: "monospace" }
                                    Label { text: sub; color: "#6f7382"; font.pixelSize: 9; elide: Text.ElideRight; Layout.fillWidth: true }
                                }
                            }

                            FunnelCard {
                                title: pm.isRu ? "Заблокировано по DNS" : "Blocked at DNS"
                                val: "" + (analyticsCard.funnel.dnsBlocked || 0)
                                sub: pm.isRu ? "Остановлено до получения IP" : "Stopped before IP lookup"
                                accent: "#a78bfa"
                            }
                            FunnelCard {
                                property int fwStage: (Number(analyticsCard.funnel.handshakeSynBlocked) || 0)
                                                      + (Number(analyticsCard.funnel.udpBlocked) || 0)
                                                      + (Number(analyticsCard.funnel.inspectBlocked) || 0)
                                                      + (Number(analyticsCard.funnel.activeBlocked) || 0)
                                title: pm.isRu ? "Оборвано при подключении" : "Aborted on Connect"
                                val: "" + ((Number(analyticsCard.funnel.kernelPreHandshakeBlocked) || 0) + fwStage)
                                sub: (pm.isRu ? "В ядре: " : "Kernel: ") + (analyticsCard.funnel.kernelPreHandshakeBlocked || 0)
                                     + (pm.isRu ? " • Фаервол: " : " • Firewall: ") + fwStage
                                accent: "#f03c3c"
                            }
                            FunnelCard {
                                title: pm.isRu ? "Не выпущено в сеть" : "Prevented Outbound Data"
                                val: pm.formatBytesShort(Number(analyticsCard.totals.blockedBytes) || 0)
                                sub: (analyticsCard.totals.blockedPackets || 0) + (pm.isRu ? " пак. • " : " pkts • ")
                                     + (analyticsCard.totals.blockedPerMin || 0) + (pm.isRu ? " поп/мин" : " att/min")
                                accent: "#f59e0b"
                            }
                            FunnelCard {
                                title: pm.isRu ? "Реальный трафик" : "Actual Network Traffic"
                                val: pm.formatBytesShort((Number(analyticsCard.totals.allowedRxBytes) || 0)
                                                         + (Number(analyticsCard.totals.allowedTxBytes) || 0))
                                sub: (pm.isRu ? "Повторы TCP: " : "TCP retries: ") + (analyticsCard.totals.tcpRetransmits || 0)
                                     + ((Number(analyticsCard.totals.retryStormApps) || 0) > 0
                                        ? (" • " + analyticsCard.totals.retryStormApps + (pm.isRu ? " шумных" : " noisy")) : "")
                                accent: "#1de966"
                            }
                        }
                    }

                    // Dual-Layer Timeline Chart (Attempted/Blocked vs Real)
                    Rectangle {
                        Layout.fillWidth: true
                        height: 156
                        radius: 6
                        color: "#131418"
                        border.color: "#242630"

                        ColumnLayout {
                            anchors.fill: parent
                            anchors.margins: 10
                            spacing: 6

                            RowLayout {
                                Layout.fillWidth: true
                                spacing: 8

                                Label {
                                    text: root.analyticsBytesMode
                                          ? (pm.isRu ? "Объём данных: Синий — прошло, Красный — не выпущено" : "Data Volume: Blue = Actual, Red = Blocked")
                                          : (pm.isRu ? "Попытки: Зелёный — пропущено, Красный/Фиолетовый — заблокировано" : "Attempts: Green = Allowed, Red/Purple = Blocked")
                                    color: "#cfd2dc"; font.pixelSize: 11; font.bold: true
                                    Layout.fillWidth: true
                                }

                                // Mode Switcher
                                Row {
                                    spacing: 4
                                    Rectangle {
                                        height: 20; radius: 4
                                        implicitWidth: mAttLbl.implicitWidth + 12
                                        color: !root.analyticsBytesMode ? "#1f3557" : "#1e2028"
                                        border.color: !root.analyticsBytesMode ? "#4e97fa" : "#2f323e"
                                        Label { id: mAttLbl; anchors.centerIn: parent; text: pm.isRu ? "Попытки" : "Attempts"; color: !root.analyticsBytesMode ? "#fff" : "#989aa6"; font.pixelSize: 9; font.bold: true }
                                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.analyticsBytesMode = false }
                                    }
                                    Rectangle {
                                        height: 20; radius: 4
                                        implicitWidth: mBytLbl.implicitWidth + 12
                                        color: root.analyticsBytesMode ? "#1f3557" : "#1e2028"
                                        border.color: root.analyticsBytesMode ? "#4e97fa" : "#2f323e"
                                        Label { id: mBytLbl; anchors.centerIn: parent; text: pm.isRu ? "Байты" : "Bytes"; color: root.analyticsBytesMode ? "#fff" : "#989aa6"; font.pixelSize: 9; font.bold: true }
                                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.analyticsBytesMode = true }
                                    }
                                }

                                // Window Switcher (6m vs 30m)
                                Row {
                                    spacing: 4
                                    Rectangle {
                                        height: 20; radius: 4
                                        implicitWidth: w6Lbl.implicitWidth + 10
                                        color: !root.analyticsWindow30m ? "#1d382a" : "#1e2028"
                                        border.color: !root.analyticsWindow30m ? "#1de966" : "#2f323e"
                                        Label { id: w6Lbl; anchors.centerIn: parent; text: pm.isRu ? "6 мин" : "6m"; color: !root.analyticsWindow30m ? "#1de966" : "#989aa6"; font.pixelSize: 9; font.bold: true }
                                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.analyticsWindow30m = false }
                                    }
                                    Rectangle {
                                        height: 20; radius: 4
                                        implicitWidth: w30Lbl.implicitWidth + 10
                                        color: root.analyticsWindow30m ? "#1d382a" : "#1e2028"
                                        border.color: root.analyticsWindow30m ? "#1de966" : "#2f323e"
                                        Label { id: w30Lbl; anchors.centerIn: parent; text: pm.isRu ? "30 мин" : "30m"; color: root.analyticsWindow30m ? "#1de966" : "#989aa6"; font.pixelSize: 9; font.bold: true }
                                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.analyticsWindow30m = true }
                                    }
                                }
                            }

                            AttemptChartCanvas {
                                Layout.fillWidth: true
                                Layout.fillHeight: true
                                bytesMode: root.analyticsBytesMode
                                buckets: root.analyticsWindow30m
                                         ? (analyticsCard.an.timeline1m || [])
                                         : (analyticsCard.an.timeline10s || [])
                            }
                        }
                    }

                    // Per-App Attempted vs Actual Breakdown (Noisy Apps & Hidden Load)
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 6

                        RowLayout {
                            Layout.fillWidth: true
                            Label {
                                text: pm.isRu
                                      ? "Приложения: Скрытая нагрузка попыток vs Реальный трафик"
                                      : "Applications: Attempted Blocked Load vs Real Traffic"
                                color: "#dcdce4"; font.pixelSize: 11; font.bold: true
                                Layout.fillWidth: true
                            }
                            Label {
                                text: pm.isRu ? "Нажмите на приложение для подробностей" : "Click an app to inspect rules"
                                color: "#6c707e"; font.pixelSize: 10
                            }
                        }

                        Label {
                            visible: analyticsCard.noisyApps.length === 0
                            text: pm.isRu
                                  ? "Пока нет зафиксированных попыток — как только приложения начнут стучаться в сеть, здесь появится разбивка по этапам."
                                  : "No attempts recorded yet — per-app breakdown will appear here as soon as apps initiate connections."
                            color: "#6c707e"; font.pixelSize: 11
                        }

                        Repeater {
                            model: analyticsCard.noisyApps.slice(0, 8)
                            delegate: Rectangle {
                                Layout.fillWidth: true
                                implicitHeight: appAnRow.implicitHeight + 14
                                radius: 5
                                color: anAppMa.containsMouse ? "#21232d" : "#14151a"
                                border.color: modelData.retryStorm ? "#7f1d1d" : (anAppMa.containsMouse ? "#4e97fa" : "#242630")

                                RowLayout {
                                    id: appAnRow
                                    anchors.fill: parent
                                    anchors.leftMargin: 10; anchors.rightMargin: 10; anchors.topMargin: 7; anchors.bottomMargin: 7
                                    spacing: 10

                                    // App Name + Storm / Beacon Alerts + Top Targets
                                    ColumnLayout {
                                        Layout.fillWidth: true
                                        Layout.preferredWidth: 2.2
                                        spacing: 2
                                        RowLayout {
                                            spacing: 6
                                            Label {
                                                text: modelData.profileName || modelData.profileKey
                                                color: "#ffffff"; font.pixelSize: 11; font.bold: true
                                                elide: Text.ElideRight; Layout.maximumWidth: 210
                                            }
                                            Rectangle {
                                                visible: !!modelData.retryStorm
                                                height: 16; radius: 3; color: "#5c1414"; border.color: "#f03c3c"
                                                implicitWidth: stBadge.implicitWidth + 8
                                                Label { id: stBadge; anchors.centerIn: parent; text: pm.isRu ? "ЧАСТЫЕ ПОВТОРЫ" : "RETRY STORM"; color: "#ff9999"; font.pixelSize: 8; font.bold: true }
                                            }
                                            Rectangle {
                                                visible: (Number(modelData.beaconIntervalSec) || 0) > 0
                                                height: 16; radius: 3; color: "#2d1f4d"; border.color: "#a78bfa"
                                                implicitWidth: bcBadge.implicitWidth + 8
                                                Label { id: bcBadge; anchors.centerIn: parent; text: (pm.isRu ? "СТУЧИТСЯ РАЗ В " : "EVERY ~") + (modelData.beaconIntervalSec || 0) + (pm.isRu ? "с" : "s"); color: "#ddd6fe"; font.pixelSize: 8; font.bold: true }
                                            }
                                        }
                                        Label {
                                            visible: (modelData.topBlockedTargets || []).length > 0
                                            text: {
                                                var ts = modelData.topBlockedTargets || []
                                                var parts = []
                                                for (var k = 0; k < Math.min(3, ts.length); k++) {
                                                    parts.push(ts[k].target + " (" + ts[k].attempts + ")")
                                                }
                                                return parts.join("  •  ")
                                            }
                                            color: "#7f8394"; font.pixelSize: 9; font.family: "monospace"
                                            elide: Text.ElideRight; Layout.fillWidth: true
                                        }
                                    }

                                    // Stage breakdown pills (Kernel / Start / DNS)
                                    ColumnLayout {
                                        Layout.preferredWidth: 180
                                        spacing: 1
                                        Label {
                                            text: (pm.isRu ? "Заблокировано: " : "Blocked: ") + (modelData.blockedAttempts || 0)
                                                  + " (" + (modelData.blockedPerMin || 0) + (pm.isRu ? "/мин)" : "/m)")
                                            color: (Number(modelData.blockedAttempts) || 0) > 0 ? "#ff7676" : "#7e8290"
                                            font.pixelSize: 10; font.bold: true; font.family: "monospace"
                                        }
                                        Label {
                                            property int fwCnt: (Number(modelData.handshakeSynBlocked) || 0)
                                                                + (Number(modelData.udpBlocked) || 0)
                                                                + (Number(modelData.inspectBlocked) || 0)
                                                                + (Number(modelData.activeBlocked) || 0)
                                            text: (pm.isRu ? "Ядро:" : "Kern:") + (modelData.kernelPreHandshakeBlocked || 0)
                                                  + (pm.isRu ? " Фаервол:" : " FW:") + fwCnt
                                                  + " DNS:" + (modelData.dnsBlocked || 0)
                                            color: "#8a8d9b"; font.pixelSize: 9; font.family: "monospace"
                                        }
                                    }

                                    // Attempted Blocked Bytes vs Real RX/TX
                                    ColumnLayout {
                                        Layout.preferredWidth: 185
                                        spacing: 1
                                        Label {
                                            text: (pm.isRu ? "Не выпущено: " : "Prevented: ")
                                                  + pm.formatBytesShort(Number(modelData.blockedBytes) || 0)
                                                  + " (" + (modelData.blockedPackets || 0) + (pm.isRu ? " пак.)" : "p)")
                                            color: (Number(modelData.blockedBytes) || 0) > 0 ? "#fbbf24" : "#7e8290"
                                            font.pixelSize: 10; font.bold: true; font.family: "monospace"
                                        }
                                        Label {
                                            text: (pm.isRu ? "Прошло: " : "Actual: ")
                                                  + pm.formatBytesShort((Number(modelData.allowedRxBytes) || 0)
                                                                        + (Number(modelData.allowedTxBytes) || 0))
                                            color: "#6ee7b7"; font.pixelSize: 9; font.family: "monospace"
                                        }
                                    }
                                }

                                MouseArea {
                                    id: anAppMa
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: if (modelData.profileKey) root.openApp(modelData.profileKey)
                                }
                            }
                        }
                    }
                }
            }

            // 5. Recent Countries & Recently Blocked Apps + Recent Connected Countries Map
            RowLayout {
                Layout.fillWidth: true
                spacing: 14

                // Left: Recent Countries + Recently Blocked Apps
                ColumnLayout {
                    Layout.fillWidth: true
                    Layout.preferredWidth: 1
                    spacing: 12

                    Rectangle {
                        Layout.fillWidth: true
                        implicitHeight: cCol.implicitHeight + 24
                        radius: 6; color: "#18191d"; border.color: "#272932"

                        ColumnLayout {
                            id: cCol
                            anchors.fill: parent; anchors.margins: 12; spacing: 8
                            RowLayout {
                                Layout.fillWidth: true
                                spacing: 8
                                Label {
                                    text: pm.dashboardMapActiveOnly
                                          ? (pm.isRu ? "Активные подключения по странам" : "Live Connections by Country")
                                          : (pm.isRu ? "Недавние подключения по странам" : "Recent Connections by Country")
                                    color: "#dcdce4"; font.pixelSize: 12; font.bold: true
                                    Layout.fillWidth: true
                                }
                                Rectangle {
                                    height: 20; radius: 4
                                    color: pm.dashboardMapActiveOnly ? "#153224" : "#22242c"
                                    border.color: pm.dashboardMapActiveOnly ? "#1de966" : "#3a3d48"
                                    implicitWidth: mapModeLbl.implicitWidth + 12
                                    Label {
                                        id: mapModeLbl; anchors.centerIn: parent
                                        text: pm.dashboardMapActiveOnly
                                              ? (pm.isRu ? "Сейчас" : "Live")
                                              : (pm.isRu ? "История" : "History")
                                        color: pm.dashboardMapActiveOnly ? "#1de966" : "#b8bac4"
                                        font.pixelSize: 10; font.bold: true
                                    }
                                    MouseArea {
                                        anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                        onClicked: pm.setDashboardMapActiveOnly(!pm.dashboardMapActiveOnly)
                                    }
                                }
                            }
                            Label {
                                visible: (pm.connCountriesSummary || []).length === 0
                                text: pm.dashboardMapActiveOnly
                                      ? (pm.isRu ? "Сейчас нет активных внешних подключений." : "No live external country connections right now.")
                                      : (pm.isRu ? "Пока нет внешних подключений по странам." : "No external country connections recorded yet.")
                                color: "#686c78"; font.pixelSize: 11
                            }
                            Flow {
                                Layout.fillWidth: true
                                spacing: 6
                                Repeater {
                                    model: pm.connCountriesSummary || []
                                    delegate: Rectangle {
                                        height: 30; radius: 5
                                        color: cMa.containsMouse ? "#282b36" : "#20222a"
                                        border.color: cMa.containsMouse ? "#4e97fa" : "#2c2f3a"
                                        implicitWidth: crRow.implicitWidth + 16
                                        RowLayout {
                                            id: crRow; anchors.centerIn: parent; spacing: 6
                                            FlagBadge { code: modelData.code; badgeWidth: 20; badgeHeight: 14 }
                                            Label { text: modelData.name || modelData.code; color: "#ffffff"; font.pixelSize: 11 }
                                            Label { text: modelData.count; color: "#4e97fa"; font.pixelSize: 11; font.bold: true }
                                        }
                                        MouseArea {
                                            id: cMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                                            onEntered: root.hoveredCountry = modelData.code
                                            onExited: root.hoveredCountry = ""
                                            onClicked: root.openMonitorPreset(true, "all", modelData.code)
                                        }
                                    }
                                }
                            }
                        }
                    }

                    Rectangle {
                        Layout.fillWidth: true
                        implicitHeight: bCol.implicitHeight + 24
                        radius: 6; color: "#18191d"; border.color: "#272932"

                        ColumnLayout {
                            id: bCol
                            anchors.fill: parent; anchors.margins: 12; spacing: 8
                            Label {
                                text: pm.isRu ? "Недавно заблокированные приложения" : "Recently Blocked Applications"
                                color: "#dcdce4"; font.pixelSize: 12; font.bold: true
                            }
                            Label {
                                visible: (pm.blockedAppsSummary || []).length === 0
                                text: pm.isRu ? "Ни одно приложение не было заблокировано." : "No recently blocked applications."
                                color: "#686c78"; font.pixelSize: 11
                            }
                            Flow {
                                Layout.fillWidth: true
                                spacing: 6
                                Repeater {
                                    model: pm.blockedAppsSummary || []
                                    delegate: Rectangle {
                                        height: 34; radius: 5
                                        color: baMa.containsMouse ? "#2e2024" : "#221a1c"
                                        border.color: baMa.containsMouse ? "#e01d1d" : "#3b2426"
                                        implicitWidth: baRow.implicitWidth + 16
                                        RowLayout {
                                            id: baRow; anchors.centerIn: parent; spacing: 6
                                            Rectangle {
                                                width: 20; height: 20; radius: 5
                                                property bool ready: baIcon.status === Image.Ready && baIcon.implicitWidth > 1
                                                color: ready ? "transparent" : (modelData.avatarColor || "#383842")
                                                Image {
                                                    id: baIcon; anchors.fill: parent; fillMode: Image.PreserveAspectFit; smooth: true
                                                    source: "image://appicon/" + modelData.iconKey + "?v=" + pm.iconVersion
                                                    visible: parent.ready
                                                }
                                                Label { visible: !parent.ready; anchors.centerIn: parent; text: modelData.initials; color: "#fff"; font.pixelSize: 8; font.bold: true }
                                            }
                                            Label { text: modelData.name; color: "#f5dcdc"; font.pixelSize: 11 }
                                            Label { text: modelData.count; color: "#f03c3c"; font.pixelSize: 11; font.bold: true }
                                        }
                                        MouseArea {
                                            id: baMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                                            onClicked: root.openApp(modelData.profileKey)
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // Top Traffic Applications Card
                    Rectangle {
                        Layout.fillWidth: true
                        implicitHeight: topCol.implicitHeight + 24
                        radius: 6; color: "#18191d"; border.color: "#272932"

                        ColumnLayout {
                            id: topCol
                            anchors.fill: parent; anchors.margins: 12; spacing: 8
                            Label {
                                text: pm.isRu ? "Топ по трафику сейчас" : "Top Traffic Applications"
                                color: "#dcdce4"; font.pixelSize: 12; font.bold: true
                            }
                            Label {
                                visible: (pm.topTrafficApps || []).length === 0
                                text: pm.isRu ? "Пока нет данных о трафике." : "No traffic recorded yet."
                                color: "#686c78"; font.pixelSize: 11
                            }
                            Flow {
                                Layout.fillWidth: true
                                spacing: 6
                                Repeater {
                                    model: pm.topTrafficApps || []
                                    delegate: Rectangle {
                                        height: 34; radius: 5
                                        color: topMa.containsMouse ? "#1e2a3c" : "#1c1e24"
                                        border.color: topMa.containsMouse ? "#4e97fa" : "#2c303a"
                                        implicitWidth: topRow.implicitWidth + 16
                                        RowLayout {
                                            id: topRow; anchors.centerIn: parent; spacing: 6
                                            Rectangle {
                                                width: 20; height: 20; radius: 5
                                                property bool ready: topIcon.status === Image.Ready && topIcon.implicitWidth > 1
                                                color: ready ? "transparent" : (modelData.avatarColor || "#383842")
                                                Image {
                                                    id: topIcon; anchors.fill: parent; fillMode: Image.PreserveAspectFit; smooth: true
                                                    source: "image://appicon/" + modelData.iconKey + "?v=" + pm.iconVersion
                                                    visible: parent.ready
                                                }
                                                Label { visible: !parent.ready; anchors.centerIn: parent; text: modelData.initials; color: "#fff"; font.pixelSize: 8; font.bold: true }
                                            }
                                            Label { text: modelData.name; color: "#e6e8f0"; font.pixelSize: 11 }
                                            Label { text: modelData.totalStr || ""; color: "#60a5fa"; font.pixelSize: 10; font.family: "monospace"; font.bold: true }
                                        }
                                        MouseArea {
                                            id: topMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                                            onClicked: root.openApp(modelData.key)
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // Right: Connected Countries World Map (borderless unless hovered!)
                Rectangle {
                    id: dashMapRect
                    Layout.fillWidth: true
                    Layout.preferredWidth: 1.25
                    height: 290
                    radius: 6
                    color: "#111112"
                    border.color: "#272932"
                    clip: true

                    function drawCountryFlat(ctx, c, w, h) {
                        var cpolys = c.polygons || []
                        for (var k = 0; k < cpolys.length; k++) {
                            var polyRings = cpolys[k]
                            if (!polyRings || polyRings.length === 0) continue
                            if (typeof polyRings[0] === "number") polyRings = [polyRings]
                            ctx.beginPath()
                            for (var r = 0; r < polyRings.length; r++) {
                                var pts = polyRings[r]
                                if (!pts || pts.length < 6) continue
                                ctx.moveTo(pts[0] * w, pts[1] * h)
                                for (var j = 2; j < pts.length; j += 2) {
                                    ctx.lineTo(pts[j] * w, pts[j + 1] * h)
                                }
                                ctx.closePath()
                            }
                            ctx.fill("evenodd")
                            ctx.stroke()
                        }
                    }

                    Canvas {
                        id: dashMapCanvas
                        anchors.fill: parent
                        onWidthChanged: if (width > 0 && height > 0) requestPaint()
                        onHeightChanged: if (width > 0 && height > 0) requestPaint()
                        onPaint: {
                            var ctx = getContext("2d")
                            ctx.clearRect(0, 0, width, height)
                            var cs = (root.cachedWorld && root.cachedWorld.length > 0) ? root.cachedWorld : (pm.worldCountries || [])
                            if (cs.length === 0) return
                            var ccList = pm.connCountriesSummary || []
                            var activeSet = {}
                            for (var ci = 0; ci < ccList.length; ci++) {
                                activeSet[(ccList[ci].code || "").toUpperCase()] = true
                            }
                            ctx.fillStyle = "#1e1e1e"
                            ctx.strokeStyle = "#1e1e1e"
                            ctx.lineWidth = 1.5
                            for (var i = 0; i < cs.length; i++) {
                                if (!activeSet[(cs[i].code || "").toUpperCase()]) {
                                    dashMapRect.drawCountryFlat(ctx, cs[i], width, height)
                                }
                            }
                            ctx.fillStyle = "#1f4d36"
                            ctx.strokeStyle = "#1de966"
                            ctx.lineWidth = 1.1
                            for (var j = 0; j < cs.length; j++) {
                                if (activeSet[(cs[j].code || "").toUpperCase()]) {
                                    dashMapRect.drawCountryFlat(ctx, cs[j], width, height)
                                }
                            }
                        }
                        Component.onCompleted: root.syncDashMap(true)
                    }

                    Canvas {
                        id: dashMapHover
                        anchors.fill: parent
                        onPaint: {
                            var ctx = getContext("2d")
                            ctx.clearRect(0, 0, width, height)
                            if (root.hoveredCountry === "") return
                            var cs = (root.cachedWorld && root.cachedWorld.length > 0) ? root.cachedWorld : (pm.worldCountries || [])
                            ctx.fillStyle = "#315b96"
                            ctx.strokeStyle = "#85b5ff"
                            ctx.lineWidth = 1.6
                            for (var i = 0; i < cs.length; i++) {
                                if ((cs[i].code || "") === root.hoveredCountry) {
                                    dashMapRect.drawCountryFlat(ctx, cs[i], width, height)
                                }
                            }
                        }
                    }

                    Label {
                        anchors.left: parent.left; anchors.top: parent.top; anchors.margins: 10
                        text: pm.dashboardMapActiveOnly
                              ? (pm.isRu ? "Карта активных подключений" : "Live Connections Map")
                              : (pm.isRu ? "Карта стран подключений" : "Connected Countries Map")
                        color: "#9e9ea6"; font.pixelSize: 11; font.bold: true
                    }
                }
            }

            Item { height: 24 }
        }
    }

    PmWheelHelper {
        anchors.fill: dashScroll
        flickable: dashScroll
    }

    QuickSetupModal {
        id: quickSetupModal
    }

    Component.onCompleted: {
        if (pm.quickSetupNeeded && pm.connected) {
            quickSetupModal.openWizard()
        }
    }
    Connections {
        target: pm
        function onConnectionChanged() {
            if (pm.quickSetupNeeded && pm.connected && !quickSetupModal.visible) {
                quickSetupModal.openWizard()
            }
        }
    }
}
