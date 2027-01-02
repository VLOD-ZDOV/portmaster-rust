import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

Item {
    id: root
    signal goBack()
    signal openNetworkSettings()
    signal openRuleBuilder(string appKey, string settingKey, string mode)
    signal openChartDetail(string title)

    property int activeTab: 0 // 0=Connections, 1=Rules, 2=Settings, 3=Details
    property var app: pm.selectedApp
    property string lastAppKey: ""
    property string ruleDir: "+"
    property string testPathInput: ""
    property string testPathResult: ""
    property string appSetSearch: ""
    property string appSetFilter: "all" // "all" | "custom" | "filter" | "spn" | "history"
    property int appMaxExpertise: pm.settingsExpertise
    property bool confirmDelete: false
    property var appSettingsByKey: ({})
    property int appSettingsRev: 0
    property bool appSettingsInitDone: false
    property string expandedConnId: ""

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

    function flavorDisplay(fl) {
        if (fl === "native") return "Rust DPI"
        if (fl === "byedpi") return "ByeDPI"
        if (fl === "flowseal") return "Flowseal"
        return "Zapret v2"
    }

    ListModel {
        id: appSettingsKeyModel
    }

    function syncKeyListModel(lm, nextItems, keyProp, resetScroll) {
        var n = nextItems.length
        var same = (lm.count === n)
        if (same) {
            for (var i = 0; i < n; i++) {
                if (lm.get(i)[keyProp] !== nextItems[i].key) {
                    same = false
                    break
                }
            }
        }
        if (same) return false

        if (resetScroll) {
            lm.clear()
            for (var j = 0; j < n; j++) {
                var row = {}
                row[keyProp] = nextItems[j].key
                lm.append(row)
            }
            return true
        }

        var wanted = {}
        for (var w = 0; w < n; w++) wanted[nextItems[w].key] = true
        for (var r = lm.count - 1; r >= 0; r--) {
            if (!wanted[lm.get(r)[keyProp]]) lm.remove(r, 1)
        }
        for (var idx = 0; idx < n; idx++) {
            var k = nextItems[idx].key
            if (idx < lm.count && lm.get(idx)[keyProp] === k) continue
            var found = -1
            for (var s = idx + 1; s < lm.count; s++) {
                if (lm.get(s)[keyProp] === k) { found = s; break }
            }
            if (found >= 0) {
                lm.move(found, idx, 1)
            } else {
                var ins = {}
                ins[keyProp] = k
                lm.insert(idx, ins)
            }
        }
        return true
    }

    function refreshAppSettingsModel(resetScroll) {
        if (!appSettingsList) return
        var next = root.filteredAppSettings()
        var byKey = {}
        for (var i = 0; i < next.length; i++) {
            var k = next[i].key || ""
            if (k !== "") byKey[k] = next[i]
        }
        root.appSettingsByKey = byKey
        root.appSettingsRev++

        var forceReset = resetScroll || (!root.appSettingsInitDone && next.length > 0)
        var changed = syncKeyListModel(appSettingsKeyModel, next, "settingKey", forceReset)
        if (forceReset && next.length > 0) {
            root.appSettingsInitDone = true
        }
        if (changed && forceReset) {
            appSettingsList.positionViewAtBeginning()
        }
    }

    function preserveListModel(lv, nextModel, resetScroll) {
        if (!lv) return
        var prevY = lv.contentY
        lv.model = nextModel
        if (resetScroll) {
            lv.positionViewAtBeginning()
        } else {
            var restore = function() {
                if (!lv) return
                var oY = lv.originY || 0
                var maxY = oY + Math.max(0, lv.contentHeight - lv.height)
                lv.contentY = Math.max(oY, Math.min(maxY, prevY))
            }
            restore()
            Qt.callLater(restore)
        }
    }

    function refreshAllLists(resetScroll) {
        refreshAppSettingsModel(resetScroll)
        preserveListModel(appConnsList, pm.selectedAppConnections || [], resetScroll)
        preserveListModel(appRulesList, (root.app && root.app.rules) ? root.app.rules : [], resetScroll)
    }

    onAppSetSearchChanged: refreshAppSettingsModel(true)
    onAppSetFilterChanged: refreshAppSettingsModel(true)

    Connections {
        target: pm
        function onSelectedAppChanged() {
            var curKey = (pm.selectedApp && pm.selectedApp.key) ? pm.selectedApp.key : ""
            var switched = (curKey !== root.lastAppKey)
            if (switched) {
                root.lastAppKey = curKey
                root.expandedConnId = ""
                root.confirmDelete = false
                root.testPathInput = ""
                root.testPathResult = ""
                if (pathPatternField) pathPatternField.text = (pm.selectedApp && pm.selectedApp.path) ? pm.selectedApp.path : ""
            }
            root.refreshAllLists(switched)
        }
        function onSettingsChanged() { root.refreshAppSettingsModel(false) }
        function onLangChanged() { root.refreshAppSettingsModel(false) }
        function onSettingsExpertiseChanged() { root.refreshAppSettingsModel(true) }
    }

    function filteredAppSettings() {
        var list = pm.selectedAppSettings || []
        var q = appSetSearch.toLowerCase().trim()
        var out = []
        for (var i = 0; i < list.length; i++) {
            var st = list[i]
            if ((st.expertise || 0) > appMaxExpertise) continue
            if (appSetFilter === "custom" && !st.modified) continue
            if (appSetFilter === "filter" && st.subsystem !== "filter") continue
            if (appSetFilter === "spn" && st.subsystem !== "spn" && st.subsystem !== "splittun") continue
            if (appSetFilter === "history" && st.subsystem !== "history") continue
            if (q !== "") {
                var hay = ((st.key || "") + " " + (st.name || "") + " " + (st.description || "")).toLowerCase()
                if (hay.indexOf(q) < 0) continue
            }
            out.push(st)
        }
        return out
    }

    onAppChanged: {
        confirmDelete = false
    }

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: 24
        spacing: 16

        // Top Breadcrumb & Action Bar
        RowLayout {
            Layout.fillWidth: true
            spacing: 12

            Rectangle {
                height: 30
                radius: 4
                color: backMa.containsMouse ? "#2c2c2e" : "#202022"
                border.color: "#2e2e32"
                implicitWidth: backLbl.implicitWidth + 20
                Label {
                    id: backLbl
                    anchors.centerIn: parent
                    text: pm.t("app.back", pm.lang)
                    color: "#cacaca"
                    font.pixelSize: 12
                }
                MouseArea {
                    id: backMa
                    anchors.fill: parent
                    hoverEnabled: true
                    cursorShape: Qt.PointingHandCursor
                    onClicked: root.goBack()
                }
            }

            Item { Layout.fillWidth: true }

            Rectangle {
                height: 28; radius: 4
                color: expMa.containsMouse ? "#2c2c30" : "#202022"
                border.color: "#323236"
                implicitWidth: expLbl.implicitWidth + 18
                Label { id: expLbl; anchors.centerIn: parent; text: pm.t("app.export", pm.lang); color: "#cacaca"; font.pixelSize: 11 }
                MouseArea {
                    id: expMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                    onClicked: if (app.key) pm.exportProfile(app.key)
                }
            }

            Rectangle {
                visible: app.source === "local"
                height: 28; radius: 4
                color: confirmDelete ? "#811818" : (delMa.containsMouse ? "#451717" : "#2b1616")
                border.color: "#e01d1d"
                implicitWidth: delLbl.implicitWidth + 18
                Label {
                    id: delLbl; anchors.centerIn: parent
                    text: confirmDelete ? (pm.isRu ? "Подтвердить удаление?" : "Confirm Delete?") : pm.t("app.delete", pm.lang)
                    color: "#ffffff"; font.pixelSize: 11; font.bold: confirmDelete
                }
                MouseArea {
                    id: delMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                    onClicked: {
                        if (!confirmDelete) { confirmDelete = true; return }
                        pm.deleteProfile(app.key)
                        root.goBack()
                    }
                }
            }
        }

        // App Header Card (1:1 Portmaster style)
        Rectangle {
            Layout.fillWidth: true
            height: 82
            radius: 6
            color: "#1b1b1d"
            border.color: "#28282c"

            RowLayout {
                anchors.fill: parent
                anchors.leftMargin: 16
                anchors.rightMargin: 16
                spacing: 14

                Rectangle {
                    width: 48; height: 48; radius: 10
                    property bool iconReady: detailIconImg.status === Image.Ready && detailIconImg.implicitWidth > 1
                    color: iconReady ? "transparent" : (app.avatarColor || "#2a2a2e")
                    border.color: (app.blockInternet || app.action === "block") ? "#e01d1d" : (iconReady ? "transparent" : "#3a3a40")
                    Image {
                        id: detailIconImg
                        anchors.fill: parent
                        fillMode: Image.PreserveAspectFit
                        smooth: true
                        source: (app.iconKey || "") !== "" ? ("image://appicon/" + app.iconKey + "?v=" + pm.iconVersion) : ""
                        visible: parent.iconReady
                    }
                    Label {
                        visible: !parent.iconReady
                        anchors.centerIn: parent
                        text: app.initials || "A"
                        color: "#ffffff"
                        font.pixelSize: 18; font.bold: true
                    }
                }

                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 3
                    RowLayout {
                        spacing: 8
                        Label {
                            text: app.name || "-"
                            color: "#ffffff"; font.pixelSize: 18; font.bold: true
                            elide: Text.ElideRight; Layout.maximumWidth: 320
                        }
                        Rectangle {
                            height: 18; radius: 3; color: "#28282c"
                            implicitWidth: srcLbl.implicitWidth + 12
                            Label { id: srcLbl; anchors.centerIn: parent; text: app.source || "local"; color: "#9e9ea6"; font.pixelSize: 10 }
                        }
                    }
                    Label {
                        text: app.path || "-"
                        color: "#84848c"; font.pixelSize: 11; font.family: "monospace"
                        elide: Text.ElideMiddle; Layout.fillWidth: true
                    }
                }

                // Quick Block Connections + Prompt Toggle
                ColumnLayout {
                    spacing: 3
                    Label { text: pm.isRu ? "Подключения" : "Connections"; color: pm.theme.textMuted || "#76767e"; font.pixelSize: 10 }
                    RowLayout {
                        spacing: 8
                        Row {
                            spacing: 5
                            PmSwitch {
                                checked: !!app.blockInternet || app.action === "block" || app.action === "ask"
                                onToggled: function(val) {
                                    if (!app.key) return
                                    if (!val) {
                                        if (app.blockInternet) pm.setAppSetting(app.key, "filter/blockInternet", false)
                                        pm.setAppAction(app.key, "permit")
                                    } else {
                                        pm.setAppAction(app.key, "block")
                                    }
                                }
                            }
                            Label {
                                text: pm.isRu ? "Блок" : "Block"
                                color: (!!app.blockInternet || app.action === "block" || app.action === "ask") ? (pm.theme.textPrimary || "#ffffff") : (pm.theme.textSecondary || "#9e9ea6")
                                font.pixelSize: 10; font.bold: true
                                anchors.verticalCenter: parent.verticalCenter
                            }
                        }
                        Row {
                            spacing: 5
                            PmSwitch {
                                checked: app.action === "ask"
                                onToggled: function(val) {
                                    if (!app.key) return
                                    pm.setAppAction(app.key, val ? "ask" : "block")
                                }
                            }
                            Label {
                                text: pm.t("app.ask", pm.lang)
                                color: app.action === "ask" ? "#e9d81d" : (pm.theme.textSecondary || "#9e9ea6")
                                font.pixelSize: 10; font.bold: app.action === "ask"
                                anchors.verticalCenter: parent.verticalCenter
                            }
                        }
                    }
                }

                // 3-way Default Action Pills
                ColumnLayout {
                    spacing: 3
                    Label { text: pm.isRu ? "Доступ по умолчанию" : "Default Action"; color: "#76767e"; font.pixelSize: 10 }
                    Row {
                        spacing: 4
                        Repeater {
                            model: [
                                { id: "permit", label: pm.t("app.permit", pm.lang), bg: "#136734", fg: "#1de966" },
                                { id: "ask",    label: pm.t("app.ask", pm.lang),    bg: "#5c5210", fg: "#e9d81d" },
                                { id: "block",  label: pm.t("app.block", pm.lang),  bg: "#7a1515", fg: "#e01d1d" }
                            ]
                            delegate: Rectangle {
                                height: 26; radius: 4
                                implicitWidth: actTxt.implicitWidth + 16
                                color: app.action === modelData.id ? modelData.bg : "#26262a"
                                border.color: app.action === modelData.id ? modelData.fg : "#34343a"
                                Label {
                                    id: actTxt; anchors.centerIn: parent
                                    text: modelData.label
                                    color: app.action === modelData.id ? "#ffffff" : "#9e9ea6"
                                    font.pixelSize: 11; font.bold: app.action === modelData.id
                                }
                                MouseArea {
                                    anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                    onClicked: if (app.key) pm.setAppAction(app.key, modelData.id)
                                }
                            }
                        }
                    }
                }

                // 3-way Xray Routing Pills
                ColumnLayout {
                    spacing: 3
                    Label { text: "Xray VPN"; color: "#76767e"; font.pixelSize: 10 }
                    Row {
                        spacing: 4
                        Repeater {
                            model: [
                                { id: "default", label: pm.isRu ? "Авто" : "Auto",    bg: "#2d3038", fg: "#cacaca" },
                                { id: "vpn",     label: "Xray",                       bg: "#173b66", fg: "#4e97fa" },
                                { id: "direct",  label: pm.isRu ? "Прямо" : "Direct", bg: "#2e2e32", fg: "#cacaca" }
                            ]
                            delegate: Rectangle {
                                height: 26; radius: 4
                                implicitWidth: vpnTxt.implicitWidth + 14
                                color: app.vpnMode === modelData.id ? modelData.bg : "#26262a"
                                border.color: app.vpnMode === modelData.id ? modelData.fg : "#34343a"
                                Label {
                                    id: vpnTxt; anchors.centerIn: parent
                                    text: modelData.label
                                    color: app.vpnMode === modelData.id ? "#ffffff" : "#9e9ea6"
                                    font.pixelSize: 11; font.bold: app.vpnMode === modelData.id
                                }
                                MouseArea {
                                    anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                    onClicked: if (app.key) pm.setAppVpnMode(app.key, modelData.id)
                                }
                            }
                        }
                    }
                }

                // Per-App Dedicated VPN Node Picker
                ColumnLayout {
                    spacing: 3
                    Label { text: pm.isRu ? "VPN узел" : "VPN Node"; color: "#76767e"; font.pixelSize: 10 }
                    Rectangle {
                        id: appNodePickerBtn
                        height: 26; width: 200; radius: 4
                        color: (app.xrayNodeId || "") !== "" ? "#142942" : "#26262a"
                        border.color: (app.xrayNodeId || "") !== "" ? "#4e97fa" : "#34343a"
                        RowLayout {
                            anchors.fill: parent
                            anchors.leftMargin: 8; anchors.rightMargin: 8
                            spacing: 6
                            Label {
                                Layout.fillWidth: true
                                text: (app.xrayNodeName && app.xrayNodeName !== "")
                                      ? app.xrayNodeName
                                      : (pm.isRu ? "По умолчанию (глобальный)" : "Default (global)")
                                color: (app.xrayNodeId || "") !== "" ? "#ffffff" : "#9e9ea6"
                                font.pixelSize: 11; font.bold: (app.xrayNodeId || "") !== ""
                                elide: Text.ElideRight
                            }
                            Label { text: "▾"; color: "#8e8e98"; font.pixelSize: 10 }
                        }
                        MouseArea {
                            anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                            onClicked: appNodePopup.visible ? appNodePopup.close() : appNodePopup.open()
                        }
                        Popup {
                            id: appNodePopup
                            y: parent.height + 4
                            width: 260
                            height: Math.min(280, appNodePopupCol.implicitHeight + 12)
                            padding: 6
                            closePolicy: Popup.CloseOnEscape | Popup.CloseOnPressOutsideParent
                            background: Rectangle { color: "#1d1e22"; radius: 6; border.color: "#383842" }

                            ColumnLayout {
                                id: appNodePopupCol
                                anchors.fill: parent
                                spacing: 4
                                Rectangle {
                                    Layout.fillWidth: true; height: 28; radius: 4
                                    color: (app.xrayNodeId || "") === "" ? "#263246" : (defNodeMa.containsMouse ? "#282830" : "transparent")
                                    Label {
                                        anchors.verticalCenter: parent.verticalCenter
                                        anchors.left: parent.left; anchors.leftMargin: 8
                                        text: pm.isRu ? "По умолчанию (глобальный)" : "Default (global)"
                                        color: "#ffffff"; font.pixelSize: 11; font.bold: (app.xrayNodeId || "") === ""
                                    }
                                    MouseArea {
                                        id: defNodeMa
                                        anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                                        onClicked: {
                                            if (app.key) pm.setAppXrayNode(app.key, "")
                                            appNodePopup.close()
                                        }
                                    }
                                }
                                ListView {
                                    Layout.fillWidth: true
                                    implicitHeight: Math.min(220, contentHeight)
                                    clip: true
                                    spacing: 2
                                    model: pm.xrayNodes
                                    ScrollBar.vertical: PmScrollBar {}
                                    delegate: Rectangle {
                                        width: ListView.view.width; height: 28; radius: 4
                                        color: (app.xrayNodeId || "") === modelData.id ? "#173b66" : (nodeOptMa.containsMouse ? "#282830" : "transparent")
                                        RowLayout {
                                            anchors.fill: parent; anchors.leftMargin: 8; anchors.rightMargin: 8; spacing: 6
                                            Label {
                                                Layout.fillWidth: true
                                                text: modelData.name || modelData.id || ""
                                                color: "#ffffff"; font.pixelSize: 11
                                                elide: Text.ElideRight
                                            }
                                            Label {
                                                text: (modelData.protocol || "").toUpperCase()
                                                color: "#89b7ff"; font.pixelSize: 9; font.bold: true
                                            }
                                        }
                                        MouseArea {
                                            id: nodeOptMa
                                            anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                                            onClicked: {
                                                if (app.key) pm.setAppXrayNode(app.key, modelData.id)
                                                appNodePopup.close()
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // 3-way Split Tunnel Pills
                ColumnLayout {
                    spacing: 3
                    Label { text: "Split Tunnel"; color: "#76767e"; font.pixelSize: 10 }
                    Row {
                        spacing: 4
                        Repeater {
                            model: [
                                { id: "default", label: pm.isRu ? "Авто" : "Auto", bg: "#2d3038", fg: "#cacaca" },
                                { id: "on",      label: "ON",                      bg: "#5c5210", fg: "#e9d81d" },
                                { id: "off",     label: "OFF",                     bg: "#2e2e32", fg: "#cacaca" }
                            ]
                            delegate: Rectangle {
                                height: 26; radius: 4
                                implicitWidth: stTxt.implicitWidth + 14
                                color: app.splitMode === modelData.id ? modelData.bg : "#26262a"
                                border.color: app.splitMode === modelData.id ? modelData.fg : "#34343a"
                                Label {
                                    id: stTxt; anchors.centerIn: parent
                                    text: modelData.label
                                    color: app.splitMode === modelData.id ? "#ffffff" : "#9e9ea6"
                                    font.pixelSize: 11; font.bold: app.splitMode === modelData.id
                                }
                                MouseArea {
                                    anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                    onClicked: if (app.key) pm.setAppSplitMode(app.key, modelData.id)
                                }
                            }
                        }
                    }
                }
            }
        }

        // Per-App Attempted vs Actual Analytics Strip
        Rectangle {
            id: appAnStrip
            property var an: pm.selectedAppAnalytics || ({})
            visible: (an.profileKey || "") !== ""
            Layout.fillWidth: true
            height: 54
            radius: 6
            color: "#15161b"
            border.color: !!an.retryStorm ? "#7f1d1d" : "#262834"

            RowLayout {
                anchors.fill: parent
                anchors.leftMargin: 14; anchors.rightMargin: 14
                spacing: 16

                ColumnLayout {
                    spacing: 1
                    RowLayout {
                        spacing: 6
                        Label {
                            text: pm.isRu ? "АНАЛИТИКА ПОПЫТОК" : "ATTEMPT ANALYTICS"
                            color: "#8e909c"; font.pixelSize: 9; font.bold: true
                        }
                        Rectangle {
                            visible: !!appAnStrip.an.retryStorm
                            height: 15; radius: 3; color: "#5c1414"; border.color: "#f03c3c"
                            implicitWidth: adStormLbl.implicitWidth + 8
                            Label { id: adStormLbl; anchors.centerIn: parent; text: pm.isRu ? "ЧАСТЫЕ ПОВТОРЫ" : "RETRY STORM"; color: "#ff9999"; font.pixelSize: 8; font.bold: true }
                        }
                        Rectangle {
                            visible: (Number(appAnStrip.an.beaconIntervalSec) || 0) > 0
                            height: 15; radius: 3; color: "#2d1f4d"; border.color: "#a78bfa"
                            implicitWidth: adBeaconLbl.implicitWidth + 8
                            Label { id: adBeaconLbl; anchors.centerIn: parent; text: (pm.isRu ? "СТУЧИТСЯ РАЗ В " : "EVERY ~") + (appAnStrip.an.beaconIntervalSec || 0) + (pm.isRu ? "с" : "s"); color: "#ddd6fe"; font.pixelSize: 8; font.bold: true }
                        }
                    }
                    Label {
                        property int fwCnt: (Number(appAnStrip.an.handshakeSynBlocked) || 0)
                                            + (Number(appAnStrip.an.udpBlocked) || 0)
                                            + (Number(appAnStrip.an.inspectBlocked) || 0)
                                            + (Number(appAnStrip.an.activeBlocked) || 0)
                        text: (pm.isRu ? "В ядре: " : "Kernel: ") + (appAnStrip.an.kernelPreHandshakeBlocked || 0)
                              + (pm.isRu ? "  •  Фаервол: " : "  •  Firewall: ") + fwCnt
                              + "  •  DNS: " + (appAnStrip.an.dnsBlocked || 0)
                        color: "#c8cad4"; font.pixelSize: 10; font.family: "monospace"
                    }
                }

                Item { Layout.fillWidth: true }

                ColumnLayout {
                    spacing: 1
                    Label { text: pm.isRu ? "Заблокировано" : "Blocked"; color: "#7c7f8c"; font.pixelSize: 9 }
                    Label {
                        text: (appAnStrip.an.blockedAttempts || 0) + " (" + (appAnStrip.an.blockedPerMin || 0) + (pm.isRu ? "/мин)" : "/m)")
                        color: "#ff6b6b"; font.pixelSize: 12; font.bold: true; font.family: "monospace"
                    }
                }

                ColumnLayout {
                    spacing: 1
                    Label { text: pm.isRu ? "Не выпущено в сеть" : "Prevented Data"; color: "#7c7f8c"; font.pixelSize: 9 }
                    Label {
                        text: pm.formatBytesShort(Number(appAnStrip.an.blockedBytes) || 0) + " (" + (appAnStrip.an.blockedPackets || 0) + (pm.isRu ? " пак.)" : "p)")
                        color: "#fbbf24"; font.pixelSize: 12; font.bold: true; font.family: "monospace"
                    }
                }

                ColumnLayout {
                    spacing: 1
                    Label { text: pm.isRu ? "Реальный трафик" : "Actual Traffic"; color: "#7c7f8c"; font.pixelSize: 9 }
                    Label {
                        text: pm.formatBytesShort((Number(appAnStrip.an.allowedRxBytes) || 0) + (Number(appAnStrip.an.allowedTxBytes) || 0))
                        color: "#3df57f"; font.pixelSize: 12; font.bold: true; font.family: "monospace"
                    }
                }
            }
        }

        // Per-App Zapret DPI Control Strip
        Rectangle {
            Layout.fillWidth: true
            height: 44
            radius: 6
            color: "#1b1b1d"
            border.color: (app.zapretMode || "default") !== "default" || (app.zapretProfileId || "") !== "" || (app.zapretCustomArgs || "") !== "" ? "#264e36" : "#26262a"

            RowLayout {
                anchors.fill: parent
                anchors.leftMargin: 16; anchors.rightMargin: 16
                spacing: 12

                Label {
                    text: "Anti-DPI:"
                    color: "#9e9ea6"; font.pixelSize: 11; font.bold: true
                }

                // 3-way Auto / Enabled / Disabled
                Row {
                    spacing: 4
                    Repeater {
                        model: [
                            { id: "default",  label: pm.isRu ? "Авто" : "Auto",    bg: "#2d3038", fg: "#cacaca" },
                            { id: "enabled",  label: pm.isRu ? "Вкл" : "On",       bg: "#153d26", fg: "#1de966" },
                            { id: "disabled", label: pm.isRu ? "Выкл" : "Off",     bg: "#4a1b1b", fg: "#ef5350" }
                        ]
                        delegate: Rectangle {
                            property string curMode: app.zapretMode || "default"
                            height: 24; radius: 4
                            implicitWidth: zmLbl.implicitWidth + 14
                            color: curMode === modelData.id ? modelData.bg : "#26262a"
                            border.color: curMode === modelData.id ? modelData.fg : "#34343a"
                            Label {
                                id: zmLbl; anchors.centerIn: parent
                                text: modelData.label
                                color: curMode === modelData.id ? "#ffffff" : "#9e9ea6"
                                font.pixelSize: 11; font.bold: curMode === modelData.id
                            }
                            MouseArea {
                                anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                onClicked: if (app.key) pm.setAppZapretMode(app.key, modelData.id)
                            }
                        }
                    }
                }

                // Per-App Strategy Picker
                Rectangle {
                    id: appZapretPickerBtn
                    height: 24; width: 220; radius: 4
                    color: (app.zapretProfileId || "") !== "" ? "#132920" : "#26262a"
                    border.color: (app.zapretProfileId || "") !== "" ? "#1de966" : "#34343a"
                    RowLayout {
                        anchors.fill: parent; anchors.leftMargin: 8; anchors.rightMargin: 8; spacing: 6
                        Label {
                            Layout.fillWidth: true
                            text: (app.zapretProfileName && app.zapretProfileName !== "")
                                  ? app.zapretProfileName
                                  : (pm.isRu ? "Стратегия: Глобальная" : "Strategy: Global")
                            color: (app.zapretProfileId || "") !== "" ? "#ffffff" : "#9e9ea6"
                            font.pixelSize: 11; font.bold: (app.zapretProfileId || "") !== ""
                            elide: Text.ElideRight
                        }
                        Label { text: "▾"; color: "#8e8e98"; font.pixelSize: 10 }
                    }
                    MouseArea {
                        anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                        onClicked: appZapretPopup.visible ? appZapretPopup.close() : appZapretPopup.open()
                    }
                    Popup {
                        id: appZapretPopup
                        y: parent.height + 4
                        width: 280
                        height: Math.min(280, appZapretPopupCol.implicitHeight + 12)
                        padding: 6
                        closePolicy: Popup.CloseOnEscape | Popup.CloseOnPressOutsideParent
                        background: Rectangle { color: "#1d1e22"; radius: 6; border.color: "#383842" }

                        ColumnLayout {
                            id: appZapretPopupCol
                            anchors.fill: parent
                            spacing: 4
                            Rectangle {
                                Layout.fillWidth: true; height: 28; radius: 4
                                color: (app.zapretProfileId || "") === "" ? "#263246" : "transparent"
                                Label {
                                    anchors.verticalCenter: parent.verticalCenter
                                    anchors.left: parent.left; anchors.leftMargin: 8
                                    text: pm.isRu ? "Глобальная стратегия (по умолчанию)" : "Global strategy (default)"
                                    color: "#ffffff"; font.pixelSize: 11; font.bold: (app.zapretProfileId || "") === ""
                                }
                                MouseArea {
                                    anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                    onClicked: {
                                        if (app.key) pm.setAppZapretProfile(app.key, "")
                                        appZapretPopup.close()
                                    }
                                }
                            }
                            ListView {
                                Layout.fillWidth: true
                                implicitHeight: Math.min(220, contentHeight)
                                clip: true
                                spacing: 2
                                model: (pm.zapretProfiles || []).filter(function(p) {
                                    if (p.flavor === "native") return true
                                    if (Qt.platform.os !== "linux") return p.flavor === pm.zapretStatus.flavor
                                    return p.flavor === "byedpi" ? pm.zapretStatus.byedpiInstalled : pm.zapretStatus.zapret2Installed
                                })
                                ScrollBar.vertical: PmScrollBar {}
                                delegate: Rectangle {
                                    width: ListView.view.width; height: 28; radius: 4
                                    color: (app.zapretProfileId || "") === modelData.id ? "#153d26" : "transparent"
                                    RowLayout {
                                        anchors.fill: parent; anchors.leftMargin: 8; anchors.rightMargin: 8; spacing: 6
                                        Label {
                                            Layout.fillWidth: true
                                            text: modelData.name || modelData.id || ""
                                            color: "#ffffff"; font.pixelSize: 11
                                            elide: Text.ElideRight
                                        }
                                        Label {
                                            text: root.flavorDisplay(modelData.flavor)
                                            color: "#8ab8f8"; font.pixelSize: 9
                                        }
                                    }
                                    MouseArea {
                                        anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                        onClicked: {
                                            if (app.key) pm.setAppZapretProfile(app.key, modelData.id)
                                            appZapretPopup.close()
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // Compact Custom Args input
                TextField {
                    id: appZapretArgsField
                    Layout.fillWidth: true
                    implicitHeight: 26
                    placeholderText: pm.isRu ? "Свои аргументы nfqws2/winws2 для приложения..." : "Custom nfqws2/winws2 args for this app..."
                    text: app.zapretCustomArgs || ""
                    color: "#e8e8ee"; placeholderTextColor: "#6e6e78"
                    font.pixelSize: 11; font.family: "monospace"
                    background: Rectangle { color: "#141418"; radius: 4; border.color: "#2e2e36" }
                    onAccepted: if (app.key) pm.setAppZapretCustomArgs(app.key, text)
                }

                Rectangle {
                    height: 24; radius: 4
                    width: saveZA.implicitWidth + 14
                    color: "#1c2d3f"; border.color: "#4e97fa"
                    Label { id: saveZA; anchors.centerIn: parent; text: pm.isRu ? "Прим." : "Save"; color: "#ffffff"; font.pixelSize: 10 }
                    MouseArea {
                        anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                        onClicked: if (app.key) pm.setAppZapretCustomArgs(app.key, appZapretArgsField.text)
                    }
                }
            }
        }

        // 4 Stat Boxes Row
        RowLayout {
            Layout.fillWidth: true
            spacing: 12
            Repeater {
                model: [
                    { title: pm.isRu ? "Активные сейчас" : "Active Now", val: String(app.alive !== undefined ? app.alive : 0), accent: "#1de966", tip: pm.isRu ? "Открытые соединения в данный момент" : "Currently open connections" },
                    { title: pm.isRu ? "Блоков в журнале" : "Blocked in Log", val: String(app.blocked !== undefined ? app.blocked : 0), accent: "#e01d1d", tip: pm.isRu ? "Заблокированные соединения в таблице ниже (обрывы eBPF до старта видны в полоске «Аналитика попыток» выше)" : "Blocked connections in the table below (pre-handshake eBPF aborts are shown in Attempt Analytics above)" },
                    { title: pm.isRu ? "Получено (↓)" : "Received (↓)", val: app.rxStr || "0 B", accent: "#4e97fa", tip: pm.isRu ? "Входящий трафик по соединениям в журнале" : "Inbound bytes across logged connections" },
                    { title: pm.isRu ? "Отправлено (↑)" : "Sent (↑)", val: app.txStr || "0 B", accent: "#cacaca", tip: pm.isRu ? "Исходящий трафик по соединениям в журнале" : "Outbound bytes across logged connections" }
                ]
                delegate: Rectangle {
                    Layout.fillWidth: true
                    height: 54
                    radius: 5
                    color: "#1b1b1d"
                    border.color: "#26262a"
                    Column {
                        anchors.centerIn: parent
                        spacing: 2
                        Label { anchors.horizontalCenter: parent.horizontalCenter; text: modelData.title; color: "#76767e"; font.pixelSize: 10 }
                        Label { anchors.horizontalCenter: parent.horizontalCenter; text: modelData.val; color: modelData.accent; font.pixelSize: 16; font.bold: true }
                    }
                    MouseArea { id: statTipMa; anchors.fill: parent; hoverEnabled: true; acceptedButtons: Qt.NoButton }
                    ToolTip.visible: statTipMa.containsMouse && (modelData.tip || "") !== ""
                    ToolTip.text: modelData.tip || ""
                    ToolTip.delay: 250
                }
            }
        }

        // Tab Switcher Row
        Row {
            spacing: 6
            Repeater {
                model: [
                    { idx: 0, label: pm.t("app.connections", pm.lang) + " (" + pm.selectedAppConnections.length + ")" },
                    { idx: 1, label: pm.t("app.rules", pm.lang) + " (" + (app.rules ? app.rules.length : 0) + ")" },
                    { idx: 2, label: pm.t("app.settings", pm.lang) },
                    { idx: 3, label: pm.t("app.details", pm.lang) }
                ]
                delegate: Rectangle {
                    height: 30; radius: 4
                    implicitWidth: tabLbl.implicitWidth + 24
                    color: root.activeTab === modelData.idx ? "#2e2e34" : "#1c1c1e"
                    border.color: root.activeTab === modelData.idx ? "#4e97fa" : "#2a2a2e"
                    Label {
                        id: tabLbl; anchors.centerIn: parent
                        text: modelData.label
                        color: root.activeTab === modelData.idx ? "#ffffff" : "#8e8e94"
                        font.pixelSize: 12; font.bold: root.activeTab === modelData.idx
                    }
                    MouseArea {
                        anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                        onClicked: root.activeTab = modelData.idx
                    }
                }
            }
        }

        // Tab Content Area
        StackLayout {
            Layout.fillWidth: true
            Layout.fillHeight: true
            currentIndex: root.activeTab

            // TAB 0: APP CONNECTIONS + ACTIVITY GRAPH
            ColumnLayout {
                spacing: 10

                // Per-App Activity Graph Card (Connections or RX/TX Data)
                Rectangle {
                    visible: !pm.hideGraphs
                    Layout.fillWidth: true
                    height: 152
                    radius: 6
                    color: pm.theme.surface || "#18181a"
                    border.color: pm.theme.border || "#26262a"

                    ColumnLayout {
                        anchors.fill: parent
                        anchors.margins: 10
                        spacing: 6

                        PmChartHeader {
                            title: pm.isRu
                                   ? (pm.chartDataMode ? "График трафика приложения (RX / TX)" : "График соединений приложения")
                                   : (pm.chartDataMode ? "App Traffic Timeline (RX / TX)" : "App Connections Graph")
                            showInternetToggle: true
                            internetOnly: pm.appChartInternetOnly
                            onToggleInternet: pm.setAppChartInternetOnly(!pm.appChartInternetOnly)
                            okCount: pm.appChartInternetOnly ? pm.selectedAppInetAllowed : pm.selectedAppAllAllowed
                            blockedCount: pm.appChartInternetOnly ? pm.selectedAppInetBlocked : pm.selectedAppAllBlocked
                            rxStr: pm.appChartInternetOnly ? (root.app.rxInetStr || "0 B") : (root.app.rxStr || "0 B")
                            txStr: pm.appChartInternetOnly ? (root.app.txInetStr || "0 B") : (root.app.txStr || "0 B")
                        }

                        ConnChartCanvas {
                            Layout.fillWidth: true
                            Layout.fillHeight: true
                            showAxes: true
                            dataMode: pm.chartDataMode
                            bins: pm.selectedAppChartBins
                            onChartClicked: root.openChartDetail((root.app.name || "App") + " — " + (pm.isRu ? "детализация графика" : "Chart Details"))
                        }
                    }
                }

                Rectangle {
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    color: "#18181a"
                    radius: 6
                    border.color: "#26262a"

                    ColumnLayout {
                        anchors.fill: parent
                        anchors.margins: 8
                        spacing: 4

                        Rectangle {
                            Layout.fillWidth: true
                            height: 26
                            radius: 4
                            color: "#1b1b1e"
                            RowLayout {
                                anchors.fill: parent
                                anchors.leftMargin: 12; anchors.rightMargin: 12
                                spacing: 10
                                Item { Layout.preferredWidth: 24; Layout.minimumWidth: 24; Layout.maximumWidth: 24 }
                                Label { text: pm.isRu ? "Время" : "Time"; color: "#76767e"; font.pixelSize: 10; font.bold: true; Layout.preferredWidth: 68; Layout.minimumWidth: 68; Layout.maximumWidth: 68 }
                                Label { text: pm.isRu ? "Домен" : "Domain"; color: "#76767e"; font.pixelSize: 10; font.bold: true; Layout.preferredWidth: 210 }
                                Label { text: pm.isRu ? "IP:Порт" : "IP:Port"; color: "#76767e"; font.pixelSize: 10; font.bold: true; Layout.preferredWidth: 144 }
                                Label { text: pm.isRu ? "Протокол" : "Proto"; color: "#76767e"; font.pixelSize: 10; font.bold: true; Layout.preferredWidth: 42 }
                                Label { text: pm.isRu ? "Вердикт" : "Verdict"; color: "#76767e"; font.pixelSize: 10; font.bold: true; Layout.preferredWidth: 90 }
                                Label { text: pm.isRu ? "Причина" : "Reason"; color: "#76767e"; font.pixelSize: 10; font.bold: true; Layout.fillWidth: true }
                                Label { text: pm.isRu ? "Трафик" : "Traffic"; color: "#76767e"; font.pixelSize: 10; font.bold: true }
                                Item { Layout.preferredWidth: 132 }
                            }
                        }

                        ListView {
                            id: appConnsList
                            Layout.fillWidth: true
                            Layout.fillHeight: true
                            clip: true
                            spacing: 4
                            ScrollBar.vertical: PmScrollBar {}
                            PmWheelHelper {}
                            Component.onCompleted: root.preserveListModel(appConnsList, pm.selectedAppConnections || [], true)

                            delegate: Rectangle {
                                id: appConnRow
                                width: ListView.view.width
                                property bool expanded: root.expandedConnId === (modelData.id || "")
                                height: expanded ? Math.max(114, appConnCol.implicitHeight + 12) : 40
                                radius: 4
                                color: expanded ? "#232328" : (appRowMa.containsMouse ? "#212126" : (index % 2 === 0 ? "#1d1d20" : "#19191b"))
                                border.color: expanded ? "#343744" : "transparent"

                                MouseArea {
                                    id: appRowMa
                                    z: -1
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: function(m) {
                                        if (m.modifiers & Qt.ControlModifier) {
                                            pm.copyToClipboard(modelData.domain || modelData.ip || "")
                                            return
                                        }
                                        var cid = modelData.id || ""
                                        root.expandedConnId = (root.expandedConnId === cid) ? "" : cid
                                    }
                                }

                                ColumnLayout {
                                    id: appConnCol
                                    anchors.left: parent.left; anchors.right: parent.right
                                    anchors.top: parent.top
                                    anchors.leftMargin: 12; anchors.rightMargin: 12
                                    anchors.topMargin: 8; anchors.bottomMargin: 8
                                    spacing: 8

                                    RowLayout {
                                        Layout.fillWidth: true
                                        spacing: 10

                                        Row {
                                            Layout.preferredWidth: 24; Layout.minimumWidth: 24; Layout.maximumWidth: 24
                                            spacing: 4
                                            Rectangle {
                                                width: 8; height: 8; radius: 4; anchors.verticalCenter: parent.verticalCenter
                                                color: root.verdictFg(modelData.verdict, modelData.tunneled)
                                            }
                                            Label {
                                                text: modelData.direction === "inbound" ? "↙" : "↗"
                                                color: "#76767e"; font.pixelSize: 10
                                            }
                                        }
                                        Item {
                                            Layout.preferredWidth: 68; Layout.minimumWidth: 68; Layout.maximumWidth: 68
                                            height: 20
                                            Label {
                                                anchors.fill: parent
                                                verticalAlignment: Text.AlignVCenter
                                                text: modelData.timeStr || "—"
                                                color: "#80828c"; font.pixelSize: 11; font.family: "monospace"
                                                elide: Text.ElideRight
                                            }
                                            MouseArea {
                                                id: appTimeMa
                                                anchors.fill: parent
                                                hoverEnabled: true
                                                acceptedButtons: Qt.NoButton
                                            }
                                            ToolTip.visible: appTimeMa.containsMouse && (modelData.fullTimeStr || "") !== "—"
                                            ToolTip.text: modelData.fullTimeStr || ""
                                            ToolTip.delay: 250
                                        }
                                        Label {
                                            Layout.preferredWidth: 210
                                            text: modelData.domain || modelData.ip || "-"
                                            color: pm.theme.textPrimary || "#ffffff"; font.pixelSize: 12; font.bold: true
                                            elide: Text.ElideRight
                                        }
                                        Label {
                                            text: (modelData.ip || "") + (modelData.port > 0 ? (":" + modelData.port) : "")
                                            color: "#888890"; font.pixelSize: 11; font.family: "monospace"
                                            elide: Text.ElideRight
                                            Layout.preferredWidth: 144
                                        }
                                        Label { text: modelData.proto || ""; color: "#76767e"; font.pixelSize: 11; Layout.preferredWidth: 42 }
                                        Item {
                                            Layout.preferredWidth: 90
                                            height: 18
                                            Rectangle {
                                                height: 18; radius: 3
                                                width: Math.min(90, appVdLbl.implicitWidth + 10)
                                                color: root.verdictBg(modelData.verdict, modelData.tunneled)
                                                Label {
                                                    id: appVdLbl; anchors.centerIn: parent
                                                    text: root.verdictLabel(modelData.verdict, modelData.tunneled)
                                                    color: root.verdictFg(modelData.verdict, modelData.tunneled)
                                                    font.pixelSize: 9; font.bold: true
                                                }
                                            }
                                        }
                                        Rectangle {
                                            visible: (modelData.country || "") !== ""
                                            height: 18; radius: 3; color: "#28282c"
                                            implicitWidth: ccTxt.implicitWidth + 10
                                            Label { id: ccTxt; anchors.centerIn: parent; text: modelData.country || ""; color: "#cacaca"; font.pixelSize: 10 }
                                        }
                                        Label { text: modelData.reason || ""; color: "#84848c"; font.pixelSize: 11; elide: Text.ElideRight; Layout.fillWidth: true }
                                        Label { text: modelData.bytes || ""; color: "#cacaca"; font.pixelSize: 11 }

                                        Rectangle {
                                            height: 22; radius: 3; color: "#136734"
                                            implicitWidth: pTxt.implicitWidth + 12
                                            Label { id: pTxt; anchors.centerIn: parent; text: "+ " + pm.t("app.permit", pm.lang); color: "#ffffff"; font.pixelSize: 10 }
                                            ToolTip.visible: pAppMa.containsMouse; ToolTip.text: pm.isRu ? "Ctrl+Клик: глобальное правило" : "Ctrl+Click: Global rule"; ToolTip.delay: 300
                                            MouseArea {
                                                id: pAppMa
                                                anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                                                onClicked: function(m) {
                                                    if (m.modifiers & Qt.ControlModifier) pm.allowOrBlockConnectionGlobal(modelData.id, true)
                                                    else pm.allowOrBlockConnection(modelData.id, true)
                                                }
                                            }
                                        }
                                        Rectangle {
                                            height: 22; radius: 3; color: "#7a1515"
                                            implicitWidth: bTxt.implicitWidth + 12
                                            Label { id: bTxt; anchors.centerIn: parent; text: "- " + pm.t("app.block", pm.lang); color: "#ffffff"; font.pixelSize: 10 }
                                            ToolTip.visible: bAppMa.containsMouse; ToolTip.text: pm.isRu ? "Ctrl+Клик: глобальное правило" : "Ctrl+Click: Global rule"; ToolTip.delay: 300
                                            MouseArea {
                                                id: bAppMa
                                                anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                                                onClicked: function(m) {
                                                    if (m.modifiers & Qt.ControlModifier) pm.allowOrBlockConnectionGlobal(modelData.id, false)
                                                    else pm.allowOrBlockConnection(modelData.id, false)
                                                }
                                            }
                                        }
                                    }

                                    // Expanded connection details
                                    Rectangle {
                                        visible: appConnRow.expanded
                                        Layout.fillWidth: true
                                        implicitHeight: appDetCol.implicitHeight + 14
                                        radius: 5
                                        color: "#14151a"
                                        border.color: "#2a2d38"

                                        ColumnLayout {
                                            id: appDetCol
                                            anchors.fill: parent; anchors.margins: 7
                                            spacing: 5
                                            Label {
                                                Layout.fillWidth: true; wrapMode: Text.WordWrap
                                                color: "#d4d4dc"; font.pixelSize: 11
                                                text: (modelData.reason || (pm.isRu ? "Разрешено правилом по умолчанию" : "Permitted by default policy"))
                                                      + (modelData.reasonOptionKey ? ("  [" + modelData.reasonOptionKey + "]") : "")
                                                      + (modelData.filterLists ? ((pm.isRu ? "  • Списки: " : "  • Lists: ") + modelData.filterLists) : "")
                                            }
                                            RowLayout {
                                                Layout.fillWidth: true; spacing: 14
                                                Label {
                                                    color: "#9e9ea8"; font.pixelSize: 10; font.family: "monospace"
                                                    text: (modelData.direction === "inbound" ? (pm.isRu ? "↙ Входящее" : "↙ Inbound") : (pm.isRu ? "↗ Исходящее" : "↗ Outbound"))
                                                          + (modelData.scope ? (" • " + root.scopeLabel(modelData.scope)) : "")
                                                          + (modelData.encrypted ? " • 🔒 TLS" : "")
                                                }
                                                Label {
                                                    visible: (modelData.localIp || "") !== ""
                                                    color: "#8a8c96"; font.pixelSize: 10; font.family: "monospace"
                                                    text: (pm.isRu ? "Локальный: " : "Local: ") + (modelData.localIp || "") + (modelData.localPort > 0 ? (":" + modelData.localPort) : "")
                                                }
                                                Label {
                                                    color: "#cfd2dc"; font.pixelSize: 10; font.family: "monospace"
                                                    text: "↓ " + (modelData.rxStr || "0 B") + "  ↑ " + (modelData.txStr || "0 B")
                                                }
                                                Label {
                                                    color: modelData.active ? "#1de966" : "#8a8c96"; font.pixelSize: 10
                                                    text: modelData.active ? (pm.isRu ? "● Активно" : "● Active") : (pm.isRu ? "○ Завершено" : "○ Ended")
                                                }
                                                Item { Layout.fillWidth: true }
                                                Rectangle {
                                                    height: 20; radius: 3; color: "#22242c"; border.color: "#363846"
                                                    implicitWidth: cpAppLbl.implicitWidth + 12
                                                    Label { id: cpAppLbl; anchors.centerIn: parent; text: pm.isRu ? "Копировать" : "Copy"; color: "#cacaca"; font.pixelSize: 9 }
                                                    MouseArea {
                                                        anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                                        onClicked: pm.copyToClipboard(modelData.domain || modelData.ip || "")
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }

                            Label {
                                anchors.centerIn: parent
                                visible: pm.selectedAppConnections.length === 0
                                text: pm.isRu ? "У этого приложения пока нет записанных соединений." : "No recorded connections for this app yet."
                                color: "#76767e"; font.pixelSize: 13
                            }
                        }
                    }
                }
            }

            // TAB 1: RULES & ROUTING
            ColumnLayout {
                spacing: 12

                Rectangle {
                    Layout.fillWidth: true
                    height: 86
                    radius: 6
                    color: "#1b1b1d"
                    border.color: "#28282c"

                    ColumnLayout {
                        anchors.fill: parent
                        anchors.margins: 12
                        spacing: 8

                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 8

                            TextField {
                                id: rulePatternInput
                                Layout.fillWidth: true
                                placeholderText: pm.isRu ? "Домен, IP, CIDR или GeoSite (напр. .google.com, 192.168.1.0/24, geosite:youtube)" : "Domain, IP, CIDR or GeoSite (e.g. .google.com, 192.168.1.0/24)"
                                placeholderTextColor: "#66666e"
                                color: pm.theme.textPrimary || "#ffffff"; font.pixelSize: 12; font.family: "monospace"
                                background: Rectangle { color: pm.theme.inputBg || "#121213"; radius: 4; border.color: rulePatternInput.activeFocus ? "#4e97fa" : (pm.theme.border || "#2e2e32") }
                                function submitRule(dir) {
                                    var txt = rulePatternInput.text.trim()
                                    if (txt === "" || !app.key) return
                                    var rule = (txt.startsWith("+") || txt.startsWith("-")) ? txt : (dir + " " + txt)
                                    pm.addAppRule(app.key, rule)
                                    rulePatternInput.text = ""
                                }
                                onAccepted: submitRule(root.ruleDir)
                            }

                            Rectangle {
                                height: 30; radius: 4; color: "#136734"; border.color: "#1de966"
                                implicitWidth: addAllowLbl.implicitWidth + 18
                                Label { id: addAllowLbl; anchors.centerIn: parent; text: pm.isRu ? "+ Разрешить" : "+ Add Allow"; color: "#ffffff"; font.pixelSize: 11; font.bold: true }
                                MouseArea {
                                    anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                    onClicked: rulePatternInput.submitRule("+")
                                }
                            }

                            Rectangle {
                                height: 30; radius: 4; color: "#7a1515"; border.color: "#e01d1d"
                                implicitWidth: addBlockLbl.implicitWidth + 18
                                Label { id: addBlockLbl; anchors.centerIn: parent; text: pm.isRu ? "- Блокировать" : "- Add Block"; color: "#ffffff"; font.pixelSize: 11; font.bold: true }
                                MouseArea {
                                    anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                    onClicked: rulePatternInput.submitRule("-")
                                }
                            }

                            Rectangle {
                                height: 30; radius: 4; color: "#1c283a"; border.color: "#4e97fa"
                                implicitWidth: rbAppLbl.implicitWidth + 16
                                Label { id: rbAppLbl; anchors.centerIn: parent; text: pm.isRu ? "⚙ Конструктор" : "⚙ Builder"; color: "#89b7ff"; font.pixelSize: 11; font.bold: true }
                                MouseArea {
                                    anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                    onClicked: if (app.key) root.openRuleBuilder(app.key, "endpoints", "firewall")
                                }
                            }
                        }

                        // Quick Preset Rule Chips
                        RowLayout {
                            spacing: 6
                            Label { text: pm.isRu ? "Шаблоны:" : "Quick presets:"; color: "#76767e"; font.pixelSize: 11 }
                            Repeater {
                                model: [
                                    { label: "+ HTTPS (443)", val: "+ * 443" },
                                    { label: "+ LAN",         val: "+ LAN" },
                                    { label: "- Ads / Trackers", val: "- geosite:category-ads-all" },
                                    { label: "+ KDE Connect LAN", val: "+ LAN 1714-1764" }
                                ]
                                delegate: Rectangle {
                                    height: 22; radius: 3; color: "#252529"; border.color: "#34343c"
                                    implicitWidth: preLbl.implicitWidth + 14
                                    Label { id: preLbl; anchors.centerIn: parent; text: modelData.label; color: "#cacaca"; font.pixelSize: 10 }
                                    MouseArea {
                                        anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                        onClicked: if (app.key) pm.addAppRule(app.key, modelData.val)
                                    }
                                }
                            }
                        }
                    }
                }

                Rectangle {
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    radius: 6
                    color: "#18181a"
                    border.color: "#26262a"

                    ListView {
                        id: appRulesList
                        anchors.fill: parent
                        anchors.margins: 8
                        clip: true
                        spacing: 4
                        ScrollBar.vertical: PmScrollBar {}
                        PmWheelHelper {}
                        Component.onCompleted: root.preserveListModel(appRulesList, (root.app && root.app.rules) ? root.app.rules : [], true)

                        delegate: Rectangle {
                            width: ListView.view.width
                            height: 38
                            radius: 4
                            color: "#1e1e21"

                            RowLayout {
                                anchors.fill: parent
                                anchors.leftMargin: 12; anchors.rightMargin: 12
                                spacing: 10

                                Rectangle {
                                    width: 24; height: 22; radius: 3
                                    color: modelData.allow ? "#136734" : "#7a1515"
                                    Label {
                                        anchors.centerIn: parent
                                        text: modelData.allow ? "+" : "-"
                                        color: "#ffffff"; font.bold: true; font.pixelSize: 13
                                    }
                                }
                                Label {
                                    text: modelData.pattern || modelData.raw || ""
                                    color: "#ffffff"; font.pixelSize: 12; font.family: "monospace"
                                    Layout.fillWidth: true
                                }
                                Rectangle {
                                    height: 24; radius: 3; color: "#262834"; border.color: "#4e97fa"
                                    implicitWidth: promLbl.implicitWidth + 14
                                    Label { id: promLbl; anchors.centerIn: parent; text: pm.t("app.promote", pm.lang); color: "#4e97fa"; font.pixelSize: 10; font.bold: true }
                                    MouseArea {
                                        anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                        onClicked: pm.promoteRuleToGlobal("filter/endpoints", modelData.raw)
                                    }
                                }
                                Rectangle {
                                    width: 26; height: 24; radius: 3; color: "#341818"
                                    Label { anchors.centerIn: parent; text: "✕"; color: "#e01d1d"; font.pixelSize: 11 }
                                    MouseArea {
                                        anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                        onClicked: if (app.key) pm.removeAppRule(app.key, modelData.raw)
                                    }
                                }
                            }
                        }

                        Label {
                            anchors.centerIn: parent
                            visible: !app.rules || app.rules.length === 0
                            text: pm.isRu ? "Персональных правил фильтрации пока нет." : "No per-app endpoint rules configured."
                            color: "#76767e"; font.pixelSize: 13
                        }
                    }
                }
            }

            // TAB 2: PER-APP SETTINGS (Full parity with Global Settings)
            ColumnLayout {
                spacing: 10

                // Quick Per-App Network Scope Card + Global DNS Link
                Rectangle {
                    Layout.fillWidth: true
                    implicitHeight: appQuickCol.implicitHeight + 20
                    radius: 6
                    color: !!app.blockInternet ? "#261618" : "#1b1b1d"
                    border.color: !!app.blockInternet ? "#e01d1d" : "#26262a"

                    ColumnLayout {
                        id: appQuickCol
                        anchors.fill: parent
                        anchors.margins: 10
                        spacing: 8

                        Flow {
                            Layout.fillWidth: true
                            spacing: 14

                            RowLayout {
                                spacing: 7
                                PmSwitch {
                                    checked: !!app.blockInternet
                                    onToggled: if (app.key) pm.setAppSetting(app.key, "filter/blockInternet", checked)
                                }
                                Label {
                                    text: pm.isRu ? "Блокировать Интернет" : "Block Internet"
                                    color: !!app.blockInternet ? "#ff8888" : "#ffffff"
                                    font.pixelSize: 12; font.bold: true
                                }
                                Rectangle {
                                    visible: !!app.overriddenInternet
                                    width: 18; height: 18; radius: 3; color: "#1c2838"; border.color: "#4e97fa"
                                    Label { anchors.centerIn: parent; text: "↺"; color: "#7bb5ff"; font.pixelSize: 11; font.bold: true }
                                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: if (app.key) pm.resetAppSetting(app.key, "filter/blockInternet") }
                                }
                            }

                            RowLayout {
                                spacing: 7
                                PmSwitch {
                                    checked: !!app.blockLan
                                    onToggled: if (app.key) pm.setAppSetting(app.key, "filter/blockLAN", checked)
                                }
                                Label { text: pm.isRu ? "Блокировать LAN" : "Block LAN"; color: "#dcdce2"; font.pixelSize: 12 }
                                Rectangle {
                                    visible: !!app.overriddenLan
                                    width: 18; height: 18; radius: 3; color: "#1c2838"; border.color: "#4e97fa"
                                    Label { anchors.centerIn: parent; text: "↺"; color: "#7bb5ff"; font.pixelSize: 11; font.bold: true }
                                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: if (app.key) pm.resetAppSetting(app.key, "filter/blockLAN") }
                                }
                            }

                            RowLayout {
                                spacing: 7
                                PmSwitch {
                                    checked: !!app.blockP2p
                                    onToggled: if (app.key) pm.setAppSetting(app.key, "filter/blockP2P", checked)
                                }
                                Label { text: pm.isRu ? "Блокировать P2P" : "Block P2P"; color: "#dcdce2"; font.pixelSize: 12 }
                                Rectangle {
                                    visible: !!app.overriddenP2p
                                    width: 18; height: 18; radius: 3; color: "#1c2838"; border.color: "#4e97fa"
                                    Label { anchors.centerIn: parent; text: "↺"; color: "#7bb5ff"; font.pixelSize: 11; font.bold: true }
                                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: if (app.key) pm.resetAppSetting(app.key, "filter/blockP2P") }
                                }
                            }

                            RowLayout {
                                spacing: 7
                                PmSwitch {
                                    checked: !!app.blockInbound
                                    onToggled: if (app.key) pm.setAppSetting(app.key, "filter/blockInbound", checked)
                                }
                                Label { text: pm.isRu ? "Блокировать входящие" : "Block Inbound"; color: "#dcdce2"; font.pixelSize: 12 }
                                Rectangle {
                                    visible: !!app.overriddenInbound
                                    width: 18; height: 18; radius: 3; color: "#1c2838"; border.color: "#4e97fa"
                                    Label { anchors.centerIn: parent; text: "↺"; color: "#7bb5ff"; font.pixelSize: 11; font.bold: true }
                                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: if (app.key) pm.resetAppSetting(app.key, "filter/blockInbound") }
                                }
                            }
                        }

                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 8
                            Label {
                                text: (pm.isRu ? "Системный DNS (глобально для всех приложений): " : "Global System DNS: ") + (pm.dnsSummary || "-")
                                color: "#8e8e98"; font.pixelSize: 11
                                elide: Text.ElideRight; Layout.fillWidth: true
                            }
                            Rectangle {
                                height: 22; radius: 4; color: dnsLnkMa.containsMouse ? "#28354d" : "#212632"; border.color: "#3b5680"
                                implicitWidth: dnsLnkLbl.implicitWidth + 14
                                Label { id: dnsLnkLbl; anchors.centerIn: parent; text: pm.isRu ? "Настроить сеть и DNS →" : "Open Network & DNS →"; color: "#89b7ff"; font.pixelSize: 10; font.bold: true }
                                MouseArea { id: dnsLnkMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: root.openNetworkSettings() }
                            }
                        }
                    }
                }

                // Search, Category Pills & Expertise Toolbar
                RowLayout {
                    Layout.fillWidth: true
                    spacing: 8

                    TextField {
                        Layout.fillWidth: true
                        height: 30
                        placeholderText: pm.isRu ? "Поиск настроек приложения..." : "Search per-app settings..."
                        placeholderTextColor: "#66666e"
                        color: "#ffffff"; font.pixelSize: 12
                        onTextChanged: root.appSetSearch = text
                        background: Rectangle { color: "#1b1b1d"; radius: 4; border.color: parent.activeFocus ? "#4e97fa" : "#2c2c30" }
                    }

                    Repeater {
                        model: [
                            { id: "all",     label: pm.isRu ? "Все" : "All" },
                            { id: "custom",  label: (pm.isRu ? "Свои (" : "Custom (") + (app.customCount || 0) + ")" },
                            { id: "filter",  label: pm.isRu ? "Сеть" : "Filter" },
                            { id: "spn",     label: "Xray / Split" },
                            { id: "history", label: pm.isRu ? "История" : "History" }
                        ]
                        delegate: Rectangle {
                            height: 28; radius: 4
                            color: root.appSetFilter === modelData.id ? "#1e2c42" : "#1c1c1e"
                            border.color: root.appSetFilter === modelData.id ? "#4e97fa" : "#2a2a2e"
                            implicitWidth: afLbl.implicitWidth + 14
                            Label { id: afLbl; anchors.centerIn: parent; text: modelData.label; color: root.appSetFilter === modelData.id ? "#ffffff" : "#9e9ea6"; font.pixelSize: 10; font.bold: root.appSetFilter === modelData.id }
                            MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.appSetFilter = modelData.id }
                        }
                    }

                    Repeater {
                        model: [
                            { lvl: 0, label: pm.isRu ? "Простой" : "Simple" },
                            { lvl: 1, label: pm.isRu ? "Больше" : "More" },
                            { lvl: 2, label: pm.isRu ? "Все" : "All" }
                        ]
                        delegate: Rectangle {
                            height: 28; radius: 4
                            color: pm.settingsExpertise === modelData.lvl ? "#2c2f3a" : "#1c1c1e"
                            border.color: pm.settingsExpertise === modelData.lvl ? "#4e97fa" : "#2a2a2e"
                            implicitWidth: aeLbl.implicitWidth + 12
                            Label { id: aeLbl; anchors.centerIn: parent; text: modelData.label; color: "#ffffff"; font.pixelSize: 10 }
                            MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: pm.setSettingsExpertise(modelData.lvl) }
                        }
                    }
                }

                // Full Per-App Setting Cards (mirrored 1:1 with Global Settings)
                ListView {
                    id: appSettingsList
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    clip: true
                    cacheBuffer: 1000
                    spacing: 8
                    model: appSettingsKeyModel
                    ScrollBar.vertical: PmScrollBar {}
                    PmWheelHelper { stepSize: 195 }
                    Component.onCompleted: root.refreshAppSettingsModel(true)

                    delegate: SettingCard {
                        width: ListView.view.width - 10
                        st: {
                            var _r = root.appSettingsRev
                            return root.appSettingsByKey[model.settingKey] || ({})
                        }
                        isPerApp: true
                        appKey: app.key || ""
                        onRequestRuleBuilder: function(key, mode) {
                            root.openRuleBuilder(app.key || "", key, mode)
                        }
                    }

                    Label {
                        anchors.centerIn: parent
                        visible: appSettingsList.count === 0
                        text: root.appSetFilter === "custom"
                              ? (pm.isRu ? "У этого приложения пока все настройки наследуются глобально." : "All settings currently inherit global defaults.")
                              : (pm.isRu ? "Нет настроек под выбранный фильтр." : "No matching per-app settings.")
                        color: "#76767e"; font.pixelSize: 12
                    }
                }
            }

            // TAB 3: DETAILS & PATH TESTER (#2166)
            Rectangle {
                radius: 6
                color: "#1b1b1d"
                border.color: "#26262a"

                ColumnLayout {
                    anchors.left: parent.left; anchors.right: parent.right; anchors.top: parent.top
                    anchors.margins: 20
                    spacing: 16

                    GridLayout {
                        columns: 2
                        columnSpacing: 20
                        rowSpacing: 8
                        Label { text: pm.isRu ? "Ключ профиля:" : "Profile Key:"; color: "#76767e"; font.pixelSize: 12 }
                        Label { text: app.key || "-"; color: "#ffffff"; font.pixelSize: 12; font.family: "monospace" }
                        Label { text: pm.isRu ? "Путь к бинарнику / маска:" : "Binary / Path Pattern:"; color: "#76767e"; font.pixelSize: 12 }
                        Label { text: app.path || "-"; color: "#cacaca"; font.pixelSize: 12; font.family: "monospace" }
                        Label { text: pm.isRu ? "Отпечатки (Fingerprints):" : "Fingerprints:"; color: "#76767e"; font.pixelSize: 12 }
                        Label { text: String(app.fpCount !== undefined ? app.fpCount : 0); color: "#cacaca"; font.pixelSize: 12 }
                    }

                    Rectangle { Layout.fillWidth: true; height: 1; color: "#28282c" }

                    // Path / Wildcard (*) Pattern Editor (e.g. versioned Discord/Electron paths)
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 8
                        Label { text: pm.isRu ? "Маска пути (*) для обновляемых программ" : "Wildcard Path Pattern (*) for Auto-Updating Apps"; color: "#ffffff"; font.pixelSize: 14; font.bold: true }
                        Label {
                            Layout.fillWidth: true; wrapMode: Text.WordWrap
                            text: pm.isRu
                                  ? "Используйте * (любые символы) или ? (1 символ), чтобы профиль не слетал после обновления версии (например: /opt/discord/app-*/Discord или C:\\Users\\*\\AppData\\Local\\Discord\\app-*\\Discord.exe)."
                                  : "Use * (any characters) or ? (single char) so profiles survive versioned path changes (e.g. /opt/discord/app-*/Discord or C:\\Users\\*\\AppData\\Local\\Discord\\app-*\\Discord.exe)."
                            color: "#888890"; font.pixelSize: 11
                        }
                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 8
                            TextField {
                                id: pathPatternField
                                Layout.fillWidth: true
                                text: app.path || ""
                                placeholderText: app.path || (pm.isRu ? "/путь/к/app-*/бинарнику" : "/path/to/app-*/binary")
                                placeholderTextColor: "#66666e"
                                color: "#ffffff"; font.pixelSize: 12; font.family: "monospace"
                                background: Rectangle { color: "#121213"; radius: 4; border.color: "#2e2e32" }
                            }
                            Rectangle {
                                height: 30; radius: 4; color: "#222634"; border.color: "#3b5680"
                                implicitWidth: wVerLbl.implicitWidth + 14
                                Label { id: wVerLbl; anchors.centerIn: parent; text: pm.isRu ? "Версия → *" : "Version → *"; color: "#89b7ff"; font.pixelSize: 11; font.bold: true }
                                MouseArea {
                                    anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                    onClicked: {
                                        var p = (pathPatternField.text || app.path || "").trim()
                                        if (p === "") return
                                        // Replace versioned folders/tags like app-1.0.9165, /1.2.3/, or v1.2.3 with wildcards.
                                        p = p.replace(/(app[-_]?)[0-9]+(?:\.[0-9]+)+/gi, "$1*")
                                        p = p.replace(/([\/\\])[vV]?[0-9]+(?:\.[0-9]+){1,4}(?=[\/\\]|$)/g, "$1*")
                                        pathPatternField.text = p
                                    }
                                }
                            }
                            Rectangle {
                                height: 30; radius: 4; color: "#1b4d8c"
                                implicitWidth: savePathLbl.implicitWidth + 16
                                Label { id: savePathLbl; anchors.centerIn: parent; text: pm.isRu ? "Сохранить путь" : "Save Path"; color: "#ffffff"; font.pixelSize: 11; font.bold: true }
                                MouseArea {
                                    anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                    onClicked: {
                                        if (app.key && pathPatternField.text.trim() !== "") {
                                            pm.updateAppPathPattern(app.key, pathPatternField.text.trim(), pathPatternField.text.indexOf("*") >= 0 || pathPatternField.text.indexOf("?") >= 0)
                                        }
                                    }
                                }
                            }
                        }
                    }

                    Rectangle { Layout.fillWidth: true; height: 1; color: "#28282c" }

                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 8
                        Label { text: pm.isRu ? "Тестер пути профиля" : "Profile Path Matcher Tester"; color: "#ffffff"; font.pixelSize: 14; font.bold: true }
                        Label { text: pm.isRu ? "Проверьте, попадёт ли конкретный исполняемый файл под этот профиль (включая маску *)." : "Check whether a binary path matches this profile's LinkedPath, wildcard * pattern, or Fingerprints."; color: "#888890"; font.pixelSize: 12 }
                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 10
                            TextField {
                                Layout.fillWidth: true
                                text: root.testPathInput
                                onTextChanged: {
                                    root.testPathInput = text
                                    root.testPathResult = app.key ? pm.testAppPath(app.key, text) : ""
                                }
                                placeholderText: app.path || (pm.isRu ? "/путь/к/бинарнику" : "/path/to/binary")
                                placeholderTextColor: "#66666e"
                                color: "#ffffff"; font.pixelSize: 12; font.family: "monospace"
                                background: Rectangle { color: "#121213"; radius: 4; border.color: "#2e2e32" }
                            }
                            Rectangle {
                                visible: root.testPathResult !== ""
                                height: 30; radius: 4
                                color: root.testPathResult.startsWith("MATCH") ? "#136734" : "#402020"
                                implicitWidth: resLbl.implicitWidth + 20
                                Label { id: resLbl; anchors.centerIn: parent; text: root.testPathResult; color: "#ffffff"; font.pixelSize: 11; font.bold: true }
                            }
                        }
                    }
                }
            }
        }
    }
}
