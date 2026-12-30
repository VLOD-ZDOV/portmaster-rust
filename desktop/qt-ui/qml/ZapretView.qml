import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

Item {
    id: root
    signal openApp(string appKey)

    // Active sub-page: 0 = Overview & Auto-Tune, 1 = Strategy Matrix, 2 = Multi-Bypass / Apps
    property int activeTab: 0

    property string flavorFilter: "all"
    property string checkFilter: "all" // all | working | yt | dc | checked
    property string profileSearch: ""
    property bool showEditorDrawer: false
    property string editId: ""
    property string editName: ""
    property string editFlavor: "zapret2"
    property string editDesc: ""
    property string editTcpPorts: "80,443"
    property string editUdpPorts: "443,19294-19344,50000-50100"
    property string editArgs: ""
    property var editHosts: []

    property bool tuneYoutube: true
    property bool tuneDiscord: true
    property bool tuneQuic: false
    property bool tuneAutoApply: true
    property string tuneMode: "smart"
    property bool showFirewallWarning: false
    property string selectedFlavor: ""

    Connections {
        target: pm
        function onZapretChanged() {
            if (pm.zapretStatus && pm.zapretStatus.running && pm.zapretStatus.flavor) {
                if (root.selectedFlavor === "") {
                    root.selectedFlavor = pm.zapretStatus.flavor
                }
            }
        }
    }

    function currentFlavor() {
        var f = (root.selectedFlavor || (pm.zapretStatus ? pm.zapretStatus.flavor : "") || "native").toString().toLowerCase()
        if (f === "native" || f === "rust" || f === "builtin") return "native"
        if (f === "byedpi" || f === "ciadpi") return "byedpi"
        return f === "flowseal" ? "flowseal" : "zapret2"
    }

    function flavorLabel(fl) {
        var f = (fl || "").toString().toLowerCase()
        if (f === "native" || f === "rust" || f === "builtin") return "Rust DPI"
        if (f === "byedpi" || f === "ciadpi") return "ByeDPI"
        if (f === "flowseal") return "Flowseal"
        return "Zapret2"
    }

    function updateInfo(flavor) {
        var upd = pm.zapretUpdates || ({})
        return upd[flavor] || ({})
    }

    function voiceHint(state) {
        switch (state) {
        case "live": return pm.isRu ? "Проверяю обмен UDP в активном голосовом канале…" : "Checking UDP traffic in the active voice channel…"
        case "stun": return pm.isRu ? "Проверяю голос Discord автоматически (UDP STUN 19302)…" : "Auto-verifying Discord Voice (UDP STUN 19302)…"
        case "discovery": return pm.isRu ? "Проверяю Discord IP Discovery…" : "Checking Discord IP Discovery…"
        case "scope": return pm.isRu ? "Стратегия не покрывает UDP-порты голоса Discord." : "Strategy does not cover Discord voice UDP ports."
        case "failed": return pm.isRu ? "UDP голоса Discord не подтверждён — выбираю лучшую стратегию." : "Discord voice UDP unconfirmed — ranking best strategy."
        case "ok": return pm.isRu ? "Голос Discord (UDP STUN) подтверждён." : "Discord Voice (UDP STUN) verified."
        default: return ""
        }
    }

    function watchdogLabel(st) {
        switch (st) {
        case "healthy": return pm.isRu ? "ОК" : "OK"
        case "degraded": return pm.isRu ? "Сбой" : "Degraded"
        case "switched": return pm.isRu ? "Переключён" : "Switched"
        case "offline": return pm.isRu ? "Нет сети" : "Offline"
        case "idle": return pm.isRu ? "Ожидание" : "Idle"
        case "unavailable": return pm.isRu ? "Недоступен" : "Unavailable"
        default: return pm.isRu ? "Выкл" : "Off"
        }
    }

    function watchdogColor(st) {
        if (st === "healthy" || st === "switched") return "#1de966"
        if (st === "degraded") return "#ef5350"
        if (st === "offline") return "#fbbf24"
        return "#8e8e98"
    }

    function formatCheckedAgo(ts) {
        if (!ts || ts <= 0) return pm.isRu ? "не проверялась" : "untested"
        var diff = Math.max(0, Math.floor(Date.now() / 1000) - ts)
        if (diff < 60) return pm.isRu ? "только что" : "just now"
        if (diff < 3600) return Math.floor(diff / 60) + (pm.isRu ? " мин назад" : "m ago")
        if (diff < 86400) return Math.floor(diff / 3600) + (pm.isRu ? " ч назад" : "h ago")
        return Math.floor(diff / 86400) + (pm.isRu ? " дн назад" : "d ago")
    }

    function startSelected() {
        var fl = currentFlavor()
        if (fl === pm.zapretStatus.flavor && pm.zapretStatus.activeProfileId) {
            pm.startZapret()
            return
        }
        var profiles = pm.zapretProfiles || []
        for (var i = 0; i < profiles.length; ++i) {
            if (profiles[i].flavor === fl) {
                pm.selectZapretProfile(profiles[i].id, fl, true)
                return
            }
        }
        pm.downloadZapret(fl)
    }

    function openNewProfileDrawer() {
        root.editId = ""
        root.editHosts = []
        root.editName = ""
        root.editFlavor = root.currentFlavor()
        root.editDesc = ""
        root.editTcpPorts = "80,443"
        root.editUdpPorts = "443,19294-19344,50000-50100"
        root.editArgs = root.editFlavor === "byedpi"
            ? "-T 2 -L 3 -s 1+s -d 3+s -r 1+s -a 2"
            : "--lua-desync=fake:blob=fake_default_tls --lua-desync=multisplit:pos=1,midsld"
        root.showEditorDrawer = true
    }

    function openEditProfileDrawer(prof) {
        root.editHosts = prof.hostlist || []
        var isBuiltin = !!prof.builtin
        root.editId = isBuiltin ? "" : (prof.id || "")
        root.editName = isBuiltin ? ((prof.name || prof.id) + " (Custom)") : (prof.name || "")
        root.editFlavor = (prof.flavor || "zapret2").toString().toLowerCase()
        root.editDesc = prof.description || ""
        root.editTcpPorts = prof.tcpPorts || "80,443"
        root.editUdpPorts = prof.udpPorts || ""
        var arr = prof.args || []
        var formatted = []
        for (var i = 0; i < arr.length; i++) {
            var tok = String(arr[i])
            formatted.push(/\s/.test(tok) ? ('"' + tok.replace(/"/g, '\\"') + '"') : tok)
        }
        root.editArgs = formatted.join(" ")
        root.showEditorDrawer = true
    }

    function tokenizeArgs(input) {
        var out = []
        var cur = ""
        var quote = ""
        var inToken = false
        for (var i = 0; i < input.length; i++) {
            var ch = input.charAt(i)
            if (quote !== "") {
                if (ch === "\\" && quote === '"' && i + 1 < input.length) {
                    var nextCh = input.charAt(i + 1)
                    if (nextCh === '"' || nextCh === "\\") { cur += nextCh; i++; continue }
                }
                if (ch === quote) quote = ""
                else cur += ch
                inToken = true
            } else if (ch === '"' || ch === "'") {
                quote = ch; inToken = true
            } else if (/\s/.test(ch)) {
                if (inToken) { out.push(cur); cur = ""; inToken = false }
            } else {
                cur += ch; inToken = true
            }
        }
        if (inToken) out.push(cur)
        return out
    }

    function saveEditorProfile() {
        var nm = root.editName.trim()
        if (nm === "") return
        var payload = {
            id: root.editId.trim(),
            name: nm,
            flavor: root.editFlavor,
            description: root.editDesc.trim(),
            tcpPorts: root.editTcpPorts.trim() || "80,443",
            udpPorts: root.editUdpPorts.trim(),
            args: tokenizeArgs(root.editArgs.trim()),
            hostlist: root.editHosts,
            builtin: false
        }
        pm.saveZapretProfile(payload)
        root.showEditorDrawer = false
    }

    function filteredProfiles() {
        var src = pm.zapretProfiles || []
        var q = root.profileSearch.toLowerCase().trim()
        var fl = root.flavorFilter
        var cf = root.checkFilter
        var out = []
        for (var i = 0; i < src.length; i++) {
            var p = src[i]
            var pf = (p.flavor || "zapret2").toString().toLowerCase()
            if (fl !== "all" && pf !== fl) continue
            var chk = p.lastCheck || null
            if (cf === "checked" && !chk) continue
            if (cf === "yt" && !(chk && chk.youtubeOk)) continue
            if (cf === "dc" && !(chk && chk.discordOk)) continue
            if (cf === "working" && !(chk && chk.youtubeOk && chk.discordOk)) continue
            if (q !== "") {
                var hay = ((p.name || "") + " " + (p.id || "") + " " + (p.description || "") + " " + (p.sourceFile || "")).toLowerCase()
                if (hay.indexOf(q) < 0) continue
            }
            out.push(p)
        }
        // Sort checked working strategies to the top by score.
        out.sort(function(a, b) {
            var ca = a.lastCheck ? (a.lastCheck.score || 0) : -9999999
            var cb = b.lastCheck ? (b.lastCheck.score || 0) : -9999999
            if (ca !== cb) return cb - ca
            return (a.name || "").localeCompare(b.name || "")
        })
        return out
    }

    function checkedCount() {
        var src = pm.zapretProfiles || []
        var n = 0
        for (var i = 0; i < src.length; i++) {
            if (src[i].lastCheck) n++
        }
        return n
    }

    function overriddenApps() {
        var src = pm.allApps || []
        var out = []
        for (var i = 0; i < src.length; i++) {
            var a = src[i]
            if ((a.zapretMode && a.zapretMode !== "default") ||
                (a.zapretProfileId && a.zapretProfileId !== "") ||
                (a.zapretCustomArgs && a.zapretCustomArgs !== "")) {
                out.push(a)
            }
        }
        return out
    }

    function canAssignPerApp(flavor) {
        if (Qt.platform.os !== "windows") return true
        var fl = (flavor || "").toLowerCase()
        if (fl === "native" || fl === "byedpi") return true
        return (pm.zapretStatus.perAppIsolation || "") !== "global-only"
    }

    // Popup: Assign a strategy to an app (supports multi-bypass!)
    Popup {
        id: assignPopup
        property string profileId: ""
        property string profileName: ""
        property string flavor: ""
        property bool fromAutotune: false
        anchors.centerIn: Overlay.overlay
        width: Math.min(460, root.width - 28)
        height: Math.min(430, root.height - 28)
        modal: true
        padding: 14
        background: Rectangle { radius: 8; color: "#18181c"; border.color: "#3f4450" }
        onOpened: { appSearch.text = ""; appSearch.forceActiveFocus() }
        contentItem: ColumnLayout {
            spacing: 9
            Label {
                text: pm.isRu ? "Назначить обход приложению" : "Assign Bypass to App"
                color: "white"; font.pixelSize: 14; font.bold: true
            }
            Label {
                Layout.fillWidth: true; elide: Text.ElideRight; color: "#8ab8f8"; font.pixelSize: 12
                text: (assignPopup.flavor || "") + " · " + (assignPopup.profileName || assignPopup.profileId)
            }
            Label {
                Layout.fillWidth: true; wrapMode: Text.WordWrap; color: "#a4a4b2"; font.pixelSize: 11
                text: pm.isRu
                    ? "Приложение получит собственный слот обхода. Можно запустить несколько разных стратегий одновременно для разных приложений."
                    : "The app gets its own bypass slot. You can run multiple different strategies simultaneously for different apps."
            }
            TextField {
                id: appSearch; Layout.fillWidth: true
                placeholderText: pm.isRu ? "Найти приложение..." : "Search apps..."
                color: "white"; placeholderTextColor: "#70707c"
                background: Rectangle { color: "#24242c"; radius: 4; border.color: "#34343e" }
            }
            ListView {
                id: assignList
                Layout.fillWidth: true; Layout.fillHeight: true; clip: true; spacing: 3
                model: (pm.allApps || []).filter(function(a) {
                    return a.key && (a.name || a.id || "").toLowerCase().indexOf(appSearch.text.toLowerCase()) >= 0
                })
                ScrollBar.vertical: PmScrollBar {}
                delegate: ItemDelegate {
                    width: assignList.width - 10; height: 34
                    background: Rectangle { color: parent.hovered ? "#263246" : "#202026"; radius: 4 }
                    contentItem: RowLayout {
                        spacing: 8
                        Label { Layout.fillWidth: true; color: "white"; text: modelData.name || modelData.id; elide: Text.ElideRight; font.pixelSize: 12 }
                        Label {
                            visible: !!(modelData.zapretProfileName || modelData.zapretProfileId)
                            text: modelData.zapretProfileName || modelData.zapretProfileId || ""
                            color: "#8ab8f8"; font.pixelSize: 10
                        }
                    }
                    onClicked: {
                        if (assignPopup.fromAutotune) {
                            pm.assignTestedStrategy(modelData.key, assignPopup.profileId, assignPopup.flavor)
                        } else {
                            pm.assignAppZapret(modelData.key, assignPopup.profileId, assignPopup.flavor)
                        }
                        assignPopup.close()
                    }
                }
            }
        }
    }

    // Popup: Quick add per-app bypass (choose app + strategy)
    Popup {
        id: addAppBypassPopup
        property string pickedAppKey: ""
        property string pickedAppName: ""
        anchors.centerIn: Overlay.overlay
        width: Math.min(520, root.width - 28)
        height: Math.min(480, root.height - 28)
        modal: true
        padding: 14
        background: Rectangle { radius: 8; color: "#18181c"; border.color: "#3f4450" }
        onOpened: { pickedAppKey = ""; pickedAppName = ""; addAppSearch.text = ""; addProfSearch.text = "" }
        contentItem: ColumnLayout {
            spacing: 10
            Label {
                text: addAppBypassPopup.pickedAppKey === ""
                    ? (pm.isRu ? "Шаг 1/2: Выберите приложение" : "Step 1/2: Choose App")
                    : (pm.isRu ? ("Шаг 2/2: Стратегия для " + addAppBypassPopup.pickedAppName) : ("Step 2/2: Strategy for " + addAppBypassPopup.pickedAppName))
                color: "white"; font.pixelSize: 14; font.bold: true
            }
            TextField {
                id: addAppSearch
                visible: addAppBypassPopup.pickedAppKey === ""
                Layout.fillWidth: true
                placeholderText: pm.isRu ? "Поиск приложения..." : "Search app..."
                color: "white"; placeholderTextColor: "#70707c"
                background: Rectangle { color: "#24242c"; radius: 4; border.color: "#34343e" }
            }
            ListView {
                id: pickAppList
                visible: addAppBypassPopup.pickedAppKey === ""
                Layout.fillWidth: true; Layout.fillHeight: true; clip: true; spacing: 3
                model: (pm.allApps || []).filter(function(a) {
                    return a.key && (a.name || a.id || "").toLowerCase().indexOf(addAppSearch.text.toLowerCase()) >= 0
                })
                ScrollBar.vertical: PmScrollBar {}
                delegate: ItemDelegate {
                    width: pickAppList.width - 10; height: 34
                    background: Rectangle { color: parent.hovered ? "#263246" : "#202026"; radius: 4 }
                    contentItem: Label { color: "white"; text: modelData.name || modelData.id; elide: Text.ElideRight; font.pixelSize: 12 }
                    onClicked: {
                        addAppBypassPopup.pickedAppKey = modelData.key
                        addAppBypassPopup.pickedAppName = modelData.name || modelData.id
                    }
                }
            }
            TextField {
                id: addProfSearch
                visible: addAppBypassPopup.pickedAppKey !== ""
                Layout.fillWidth: true
                placeholderText: pm.isRu ? "Поиск стратегии..." : "Search strategy..."
                color: "white"; placeholderTextColor: "#70707c"
                background: Rectangle { color: "#24242c"; radius: 4; border.color: "#34343e" }
            }
            ListView {
                id: pickProfList
                visible: addAppBypassPopup.pickedAppKey !== ""
                Layout.fillWidth: true; Layout.fillHeight: true; clip: true; spacing: 4
                model: (pm.zapretProfiles || []).filter(function(p) {
                    if (!root.canAssignPerApp(p.flavor)) return false
                    var q = addProfSearch.text.toLowerCase().trim()
                    if (q === "") return true
                    return ((p.name || "") + " " + (p.id || "") + " " + (p.flavor || "")).toLowerCase().indexOf(q) >= 0
                })
                ScrollBar.vertical: PmScrollBar {}
                delegate: ItemDelegate {
                    width: pickProfList.width - 10; height: 38
                    background: Rectangle { color: parent.hovered ? "#263246" : "#202026"; radius: 4 }
                    contentItem: RowLayout {
                        spacing: 8
                        Label { Layout.fillWidth: true; color: "white"; text: modelData.name || modelData.id; elide: Text.ElideRight; font.pixelSize: 12 }
                        Label {
                            visible: !!(modelData.lastCheck && modelData.lastCheck.youtubeOk)
                            text: "YT ✓"; color: "#1de966"; font.pixelSize: 10; font.bold: true
                        }
                        Label {
                            visible: !!(modelData.lastCheck && modelData.lastCheck.discordOk)
                            text: "DC ✓"; color: "#1de966"; font.pixelSize: 10; font.bold: true
                        }
                        Label { text: root.flavorLabel(modelData.flavor); color: "#8e8e98"; font.pixelSize: 10 }
                    }
                    onClicked: {
                        pm.assignAppZapret(addAppBypassPopup.pickedAppKey, modelData.id, modelData.flavor)
                        addAppBypassPopup.close()
                    }
                }
            }
            RowLayout {
                Layout.fillWidth: true
                Button {
                    visible: addAppBypassPopup.pickedAppKey !== ""
                    text: pm.isRu ? "← Назад" : "← Back"
                    onClicked: addAppBypassPopup.pickedAppKey = ""
                }
                Item { Layout.fillWidth: true }
                Button {
                    text: pm.isRu ? "Закрыть" : "Close"
                    onClicked: addAppBypassPopup.close()
                }
            }
        }
    }

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: 16
        spacing: 10

        // 1. Header Card (adaptive height, never clips)
        Rectangle {
            Layout.fillWidth: true
            implicitHeight: headerCol.implicitHeight + 20
            radius: 6
            color: "#18181c"
            border.color: pm.zapretStatus.running ? "#1f5a38" : "#2a2a30"

            ColumnLayout {
                id: headerCol
                anchors.fill: parent
                anchors.margins: 10
                spacing: 8

                RowLayout {
                    Layout.fillWidth: true
                    spacing: 10

                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 8
                        Rectangle {
                            width: 9; height: 9; radius: 5
                            color: pm.zapretStatus.running ? "#1de966" : "#6b6b76"
                        }
                        Label {
                            text: pm.isRu ? "Обход DPI" : "DPI Bypass"
                            color: "#ffffff"; font.pixelSize: 16; font.bold: true
                        }
                        Rectangle {
                            height: 20; radius: 4
                            implicitWidth: stLbl.implicitWidth + 12
                            color: pm.zapretStatus.running ? "#133522" : "#24242a"
                            border.color: pm.zapretStatus.running ? "#1de966" : "#3a3a42"
                            Label {
                                id: stLbl; anchors.centerIn: parent
                                text: pm.zapretStatus.running
                                    ? (pm.isRu ? "АКТИВЕН" : "ACTIVE")
                                    : (pm.isRu ? "ОСТАНОВЛЕН" : "STOPPED")
                                color: pm.zapretStatus.running ? "#1de966" : "#9e9ea6"
                                font.pixelSize: 10; font.bold: true
                            }
                        }
                        Label {
                            Layout.fillWidth: true
                            elide: Text.ElideRight
                            color: "#8e8e98"; font.pixelSize: 11
                            property string profNm: pm.zapretStatus.activeProfileName || pm.zapretStatus.activeProfileId || "—"
                            property int slotCnt: (pm.zapretStatus.activeSlots || []).length
                            text: profNm + (slotCnt > 1 ? (" • " + slotCnt + (pm.isRu ? " обхода" : " slots")) : "")
                        }
                    }

                    // Action buttons
                    Row {
                        spacing: 6
                        Rectangle {
                            height: 28; radius: 5
                            width: runBtnLbl.implicitWidth + 20
                            color: pm.zapretStatus.running ? "#4a1b1b" : "#153d26"
                            border.color: pm.zapretStatus.running ? "#ef5350" : "#1de966"
                            Label {
                                id: runBtnLbl; anchors.centerIn: parent
                                text: pm.zapretStatus.running ? (pm.isRu ? "Остановить" : "Stop") : (pm.isRu ? "Запустить" : "Start")
                                color: "#ffffff"; font.pixelSize: 11; font.bold: true
                            }
                            MouseArea {
                                anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                onClicked: {
                                    if (pm.zapretStatus.running) {
                                        pm.stopZapret()
                                    } else if (Qt.platform.os === "windows" && root.currentFlavor() !== "byedpi" && root.currentFlavor() !== "native" && !pm.zapretStatus.firewallPausedByZapret) {
                                        root.showFirewallWarning = true
                                    } else {
                                        root.startSelected()
                                    }
                                }
                            }
                        }
                        Rectangle {
                            visible: !!pm.zapretStatus.running
                            height: 28; radius: 5
                            width: rstLbl.implicitWidth + 16
                            color: rstMa.containsMouse ? "#2e2e36" : "#24242a"
                            border.color: "#383842"
                            Label { id: rstLbl; anchors.centerIn: parent; text: pm.isRu ? "Перезапуск" : "Restart"; color: "#e2e2e8"; font.pixelSize: 11 }
                            MouseArea { id: rstMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: pm.restartZapret() }
                        }
                        Rectangle {
                            id: dlZapretBtn
                            visible: root.currentFlavor() !== "native"
                            property var info: root.updateInfo(root.currentFlavor())
                            property bool installed: root.currentFlavor() === "byedpi"
                                ? !!pm.zapretStatus.byedpiInstalled
                                : (root.currentFlavor() === "flowseal" ? !!pm.zapretStatus.flowsealInstalled : !!pm.zapretStatus.zapret2Installed)
                            property bool hasUpd: !!info.updateAvailable
                            height: 28; radius: 5
                            width: dlLbl.implicitWidth + (hasUpd ? 28 : 18)
                            color: hasUpd ? "#183f28" : "#1c2838"
                            border.color: hasUpd ? "#1de966" : "#3a5678"
                            Row {
                                anchors.centerIn: parent; spacing: 5
                                Label {
                                    id: dlLbl
                                    text: !dlZapretBtn.installed
                                        ? (pm.isRu ? "Скачать " + root.currentFlavor() : "Download " + root.currentFlavor())
                                        : (dlZapretBtn.hasUpd ? (pm.isRu ? "Обновить" : "Update") : (pm.isRu ? "Перекачать" : "Reinstall"))
                                    color: "#ffffff"; font.pixelSize: 11; font.bold: dlZapretBtn.hasUpd
                                }
                                Rectangle {
                                    visible: dlZapretBtn.hasUpd
                                    anchors.verticalCenter: parent.verticalCenter
                                    width: 14; height: 14; radius: 7; color: "#1de966"
                                    Label { anchors.centerIn: parent; text: "↑"; color: "#0b1a10"; font.pixelSize: 9; font.bold: true }
                                }
                            }
                            MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: pm.downloadZapret(root.currentFlavor()) }
                        }
                        Rectangle {
                            height: 28; width: 28; radius: 5
                            color: chkMa.containsMouse ? "#2c2c34" : "#222228"
                            border.color: "#36363e"
                            ToolTip.visible: chkMa.containsMouse
                            ToolTip.text: pm.isRu ? "Проверить обновления движков" : "Check engine updates"
                            Label { anchors.centerIn: parent; text: "↻"; color: "#cacaca"; font.pixelSize: 14 }
                            MouseArea { id: chkMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: pm.refreshZapretUpdates() }
                        }
                    }
                }

                // Sub-page Navigation Tabs + Engine Switcher
                Flow {
                    Layout.fillWidth: true
                    spacing: 8

                    Row {
                        spacing: 4
                        Repeater {
                            model: [
                                { idx: 0, label: pm.isRu ? "Обзор и автоподбор" : "Overview & Auto-Tune" },
                                { idx: 1, label: (pm.isRu ? "Матрица стратегий" : "Strategy Matrix") + (root.checkedCount() > 0 ? (" (" + root.checkedCount() + ")") : "") },
                                { idx: 2, label: (pm.isRu ? "Обходы приложений" : "Per-App Bypasses") + (root.overriddenApps().length > 0 ? (" (" + root.overriddenApps().length + ")") : "") }
                            ]
                            delegate: Rectangle {
                                property bool active: root.activeTab === modelData.idx
                                height: 28; radius: 5
                                width: tabLbl.implicitWidth + 18
                                color: active ? "#1b3352" : "#202026"
                                border.color: active ? "#4e97fa" : "#30303a"
                                Label {
                                    id: tabLbl; anchors.centerIn: parent
                                    text: modelData.label
                                    color: active ? "#ffffff" : "#a8a8b4"
                                    font.pixelSize: 11; font.bold: active
                                }
                                MouseArea {
                                    anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                    onClicked: root.activeTab = modelData.idx
                                }
                            }
                        }
                    }

                    Rectangle { width: 1; height: 22; color: "#2e2e36"; anchors.verticalCenter: undefined }

                    Row {
                        spacing: 4
                        Repeater {
                            model: [
                                { id: "native", label: "Portmaster DPI (Rust)" },
                                { id: "byedpi", label: "ByeDPI" },
                                { id: "zapret2", label: "Zapret v2" },
                                { id: "flowseal", label: "Flowseal" }
                            ]
                            delegate: Rectangle {
                                property bool active: root.currentFlavor() === modelData.id
                                property bool unsupported: modelData.id === "flowseal" && !pm.zapretStatus.supportsFlowseal
                                height: 28; radius: 5
                                width: flLbl.implicitWidth + 14
                                opacity: unsupported ? 0.5 : 1.0
                                color: active ? "#153629" : "#202026"
                                border.color: active ? "#2ab878" : "#30303a"
                                Label {
                                    id: flLbl; anchors.centerIn: parent
                                    text: modelData.label
                                    color: active ? "#ffffff" : "#a8a8b4"
                                    font.pixelSize: 11; font.bold: active
                                }
                                MouseArea {
                                    enabled: !unsupported && !pm.zapretAutotune.running
                                    anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                    onClicked: {
                                        root.selectedFlavor = modelData.id
                                        root.flavorFilter = modelData.id
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Windows Mode Switcher (only on Windows)
        Rectangle {
            visible: Qt.platform.os === "windows"
            Layout.fillWidth: true
            implicitHeight: winModeFlow.implicitHeight + 16
            radius: 6
            color: !!pm.zapretStatus.firewallPausedByZapret ? "#261d14" : "#14201b"
            border.color: !!pm.zapretStatus.firewallPausedByZapret ? "#d97706" : "#1f5a38"

            Flow {
                id: winModeFlow
                anchors.fill: parent; anchors.margins: 8
                spacing: 10
                Label {
                    text: pm.isRu ? "Режим Windows:" : "Windows Mode:"
                    color: "#e8e8ee"; font.pixelSize: 12; font.bold: true
                }
                Rectangle {
                    property bool isPm: (pm.zapretStatus.windowsMode || "portmaster") !== "zapret"
                    height: 26; radius: 4; width: pmModeLbl.implicitWidth + 16
                    color: isPm ? "#153d26" : "#222228"; border.color: isPm ? "#1de966" : "#3a3a44"
                    Label { id: pmModeLbl; anchors.centerIn: parent; text: pm.isRu ? "🛡 Portmaster + ByeDPI (без конфликта)" : "🛡 Portmaster + ByeDPI (Recommended)"; color: "#ffffff"; font.pixelSize: 11; font.bold: isPm }
                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: pm.setWindowsMode("portmaster") }
                }
                Rectangle {
                    property bool isZap: (pm.zapretStatus.windowsMode || "portmaster") === "zapret"
                    height: 26; radius: 4; width: zapModeLbl.implicitWidth + 16
                    color: isZap ? "#472c12" : "#222228"; border.color: isZap ? "#f59e0b" : "#3a3a44"
                    Label { id: zapModeLbl; anchors.centerIn: parent; text: pm.isRu ? "⚡ WinDivert (фаервол на паузе)" : "⚡ WinDivert (Firewall Paused)"; color: "#ffffff"; font.pixelSize: 11; font.bold: isZap }
                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: pm.setWindowsMode("zapret") }
                }
            }
        }

        // ============================================================
        // TAB 0: OVERVIEW, ACTIVE MULTI-SLOTS & FAST AUTO-TUNE
        // ============================================================
        ColumnLayout {
            visible: root.activeTab === 0
            Layout.fillWidth: true
            Layout.fillHeight: true
            spacing: 10

            // Quick Toggles Strip (Flow so nothing clips on narrow windows)
            Rectangle {
                Layout.fillWidth: true
                implicitHeight: togglesFlow.implicitHeight + 16
                radius: 6
                color: "#16161a"
                border.color: "#26262c"

                Flow {
                    id: togglesFlow
                    anchors.fill: parent; anchors.margins: 8
                    spacing: 14

                    Row {
                        spacing: 6
                        PmSwitch { checked: pm.zapretAutoStart; onToggled: pm.updateSetting("zapret/autoStart", checked) }
                        Label { anchors.verticalCenter: parent.verticalCenter; text: pm.isRu ? "Автозапуск" : "Auto-Start"; color: "#d4d4dc"; font.pixelSize: 11 }
                    }
                    Row {
                        spacing: 6
                        PmSwitch { checked: pm.zapretSmartScope; onToggled: pm.updateSetting("zapret/smartScope", checked) }
                        Label {
                            anchors.verticalCenter: parent.verticalCenter
                            text: pm.isRu ? "Не трогать обычные сайты" : "Smart Domain Scope"
                            color: pm.zapretSmartScope ? "#3df57f" : "#d4d4dc"; font.pixelSize: 11
                        }
                    }
                    Row {
                        spacing: 6
                        PmSwitch { checked: pm.zapretGameFilter; onToggled: pm.updateSetting("zapret/gameFilter", checked) }
                        Label { anchors.verticalCenter: parent.verticalCenter; text: "Game Filter"; color: "#d4d4dc"; font.pixelSize: 11 }
                    }
                    Row {
                        spacing: 6
                        PmSwitch { checked: pm.zapretAutoUpdate; onToggled: pm.updateSetting("zapret/autoUpdate", checked) }
                        Label { anchors.verticalCenter: parent.verticalCenter; text: pm.isRu ? "Автообновление" : "Auto-Update"; color: "#d4d4dc"; font.pixelSize: 11 }
                    }
                    Row {
                        spacing: 6
                        PmSwitch { checked: !!pm.zapretStatus.watchdogEnabled; onToggled: pm.setZapretWatchdog(checked, false) }
                        Label {
                            anchors.verticalCenter: parent.verticalCenter
                            text: "Watchdog: " + root.watchdogLabel(pm.zapretStatus.watchdogStatus || "disabled")
                            color: root.watchdogColor(pm.zapretStatus.watchdogStatus || "disabled")
                            font.pixelSize: 11; font.bold: !!pm.zapretStatus.watchdogEnabled
                        }
                        Rectangle {
                            anchors.verticalCenter: parent.verticalCenter
                            height: 22; radius: 4; color: "#22242c"; border.color: "#363846"
                            width: wdBtnLbl.implicitWidth + 12
                            Label { id: wdBtnLbl; anchors.centerIn: parent; text: pm.isRu ? "Проверить" : "Check"; color: "#89b7ff"; font.pixelSize: 10 }
                            MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: pm.setZapretWatchdog(!!pm.zapretStatus.watchdogEnabled, true) }
                        }
                        Rectangle {
                            anchors.verticalCenter: parent.verticalCenter
                            height: 22; radius: 4; color: "#1c2638"; border.color: "#4e97fa"
                            width: diagBtnLbl.implicitWidth + 14
                            Label { id: diagBtnLbl; anchors.centerIn: parent; text: pm.isRu ? "Диагностика DPI" : "Diagnose DPI"; color: "#a5ccff"; font.pixelSize: 10; font.bold: true }
                            MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: pm.runDpiDiagnostic() }
                        }
                    }
                }
            }

            // Diagnostic Result Banner (when user ran Diagnose DPI)
            Rectangle {
                visible: !!(pm.dpiDiagnostic && (pm.dpiDiagnostic.summaryRu || pm.dpiDiagnostic.summaryEn))
                Layout.fillWidth: true
                implicitHeight: diagLbl.implicitHeight + 16
                radius: 6
                color: "#151d2b"
                border.color: "#3a5680"
                Label {
                    id: diagLbl
                    anchors.fill: parent; anchors.margins: 8
                    wrapMode: Text.WordWrap
                    color: "#dbeafe"; font.pixelSize: 11
                    text: (pm.isRu ? (pm.dpiDiagnostic.summaryRu || "") : (pm.dpiDiagnostic.summaryEn || ""))
                }
            }

            // Active Multi-Bypass Slots Strip
            Rectangle {
                Layout.fillWidth: true
                property var slots: pm.zapretStatus.activeSlots || []
                implicitHeight: slotsCol.implicitHeight + 18
                radius: 6
                color: "#18181c"
                border.color: slots.length > 0 ? "#244732" : "#2a2a30"

                ColumnLayout {
                    id: slotsCol
                    anchors.fill: parent; anchors.margins: 10
                    spacing: 6

                    RowLayout {
                        Layout.fillWidth: true
                        Label {
                            text: (pm.isRu ? "Активные обходы" : "Active Bypass Slots") + " (" + (pm.zapretStatus.activeSlots || []).length + ")"
                            color: "#ffffff"; font.pixelSize: 13; font.bold: true
                        }
                        Item { Layout.fillWidth: true }
                        Rectangle {
                            height: 24; radius: 4; width: addSlotLbl.implicitWidth + 14
                            color: "#1a3048"; border.color: "#4e97fa"
                            Label { id: addSlotLbl; anchors.centerIn: parent; text: pm.isRu ? "+ Обход для приложения" : "+ App Bypass"; color: "#ffffff"; font.pixelSize: 10; font.bold: true }
                            MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: addAppBypassPopup.open() }
                        }
                    }

                    Label {
                        visible: (pm.zapretStatus.activeSlots || []).length === 0
                        text: pm.isRu ? "Сейчас нет запущенных обходов. Запустите глобальный обход, автоподбор или добавьте обход для конкретного приложения."
                                      : "No active bypasses. Start a global bypass, run Auto-Tune, or add a per-app bypass."
                        color: "#7e7e8a"; font.pixelSize: 11; wrapMode: Text.WordWrap; Layout.fillWidth: true
                    }

                    Flow {
                        visible: (pm.zapretStatus.activeSlots || []).length > 0
                        Layout.fillWidth: true
                        spacing: 8
                        Repeater {
                            model: pm.zapretStatus.activeSlots || []
                            delegate: Rectangle {
                                height: 34; radius: 5
                                width: slotRow.implicitWidth + 18
                                color: modelData.isGlobal ? "#152a20" : "#182334"
                                border.color: modelData.isGlobal ? "#1de966" : "#4e97fa"
                                Row {
                                    id: slotRow
                                    anchors.centerIn: parent; spacing: 8
                                    Label {
                                        text: modelData.isGlobal ? (pm.isRu ? "Глобальный" : "Global") : ("#" + modelData.slot + " (" + (modelData.appsCount || 0) + (pm.isRu ? " прил." : " apps") + ")")
                                        color: modelData.isGlobal ? "#1de966" : "#8ab8f8"; font.pixelSize: 10; font.bold: true
                                    }
                                    Label { text: modelData.profileName || modelData.profileId || ""; color: "#ffffff"; font.pixelSize: 11 }
                                    Label {
                                        text: root.flavorLabel(modelData.flavor) + (modelData.port > 0 ? (" :" + modelData.port) : (modelData.pid ? (" PID " + modelData.pid) : ""))
                                        color: "#8e8e98"; font.pixelSize: 10; font.family: "monospace"
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Auto-Tune Card (fills remaining height cleanly, never clips!)
            Rectangle {
                Layout.fillWidth: true
                Layout.fillHeight: true
                property var tuneResults: pm.zapretAutotune.results || []
                property bool isRunning: !!pm.zapretAutotune.running
                property string tuneHint: {
                    var t = pm.zapretAutotune
                    var hint = root.voiceHint(t.voiceState)
                    if (t.error === "no strategy passed every required check" && pm.isRu)
                        return "Ни одна DPI-стратегия не пробила все цели (пройдено " + (t.generation || 1) + " этапа подбора). Если провайдер блокирует IP напрямую — используйте Xray VPN, либо проверьте в таблице ниже отдельные рабочие стратегии."
                    if (t.error === "no internet connectivity detected" && pm.isRu)
                        return "Нет подключения к интернету."
                    if (t.error) return t.error
                    if (isRunning && hint) return hint
                    if (pm.zapretStatus.error) return pm.zapretStatus.error
                    return ""
                }
                radius: 6
                color: "#18181c"
                border.color: isRunning ? "#4e97fa" : "#2a2a30"

                ColumnLayout {
                    anchors.fill: parent; anchors.margins: 12
                    spacing: 8

                    Flow {
                        Layout.fillWidth: true
                        spacing: 10

                        Label {
                            text: pm.isRu ? "Автоподбор стратегий" : "Strategy Auto-Tune"
                            color: "#ffffff"; font.pixelSize: 13; font.bold: true
                        }
                        PmCheckBox { text: "YouTube"; checked: root.tuneYoutube; enabled: !pm.zapretAutotune.running; onToggled: root.tuneYoutube = checked }
                        PmCheckBox { text: pm.isRu ? "Discord (+голос)" : "Discord (+Voice)"; checked: root.tuneDiscord; enabled: !pm.zapretAutotune.running; onToggled: root.tuneDiscord = checked }
                        PmCheckBox { text: "QUIC"; checked: root.tuneQuic && root.tuneYoutube; enabled: root.tuneYoutube && !pm.zapretAutotune.running; onToggled: root.tuneQuic = checked }
                        PmCheckBox { text: pm.isRu ? "Автоприменение" : "Auto-Apply"; checked: root.tuneAutoApply; enabled: !pm.zapretAutotune.running; onToggled: root.tuneAutoApply = checked }

                        Row {
                            spacing: 4
                            Repeater {
                                model: [
                                    { id: "smart", label: pm.isRu ? "Умный (до пробития)" : "Smart (Auto)" },
                                    { id: "fast", label: pm.isRu ? "Быстрый" : "Fast" },
                                    { id: "generate", label: pm.isRu ? "С генерацией" : "Generate" },
                                    { id: "full", label: pm.isRu ? "Полный" : "Full" }
                                ]
                                delegate: Rectangle {
                                    property bool active: root.tuneMode === modelData.id
                                    height: 24; radius: 4; width: tmLbl.implicitWidth + 14
                                    color: active ? "#153629" : "#222228"
                                    border.color: active ? "#2ab878" : "#32323a"
                                    Label { id: tmLbl; anchors.centerIn: parent; text: modelData.label; color: active ? "#ffffff" : "#a8a8b2"; font.pixelSize: 10; font.bold: active }
                                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; enabled: !pm.zapretAutotune.running; onClicked: root.tuneMode = modelData.id }
                                }
                            }
                        }

                        Rectangle {
                            height: 28; radius: 5; width: tuneBtnLbl.implicitWidth + 20
                            color: pm.zapretAutotune.running ? "#4a1b1b" : "#173b66"
                            border.color: pm.zapretAutotune.running ? "#ef5350" : "#4e97fa"
                            Label {
                                id: tuneBtnLbl; anchors.centerIn: parent
                                text: pm.zapretAutotune.running ? (pm.isRu ? "Остановить" : "Stop") : (pm.isRu ? "Подобрать стратегию" : "Find Best Strategy")
                                color: "#ffffff"; font.pixelSize: 11; font.bold: true
                            }
                            MouseArea {
                                anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                enabled: !!pm.zapretAutotune.running || root.tuneYoutube || root.tuneDiscord
                                onClicked: {
                                    if (pm.zapretAutotune.running) pm.stopZapretAutotune()
                                    else pm.startZapretAutotune(root.currentFlavor(), root.tuneYoutube, root.tuneDiscord, root.tuneAutoApply, root.tuneMode, root.tuneQuic && root.tuneYoutube, root.tuneDiscord)
                                }
                            }
                        }
                    }

                    Label {
                        Layout.fillWidth: true
                        visible: text.length > 0
                        text: parent.parent.tuneHint
                        wrapMode: Text.WordWrap
                        color: "#fbbf24"; font.pixelSize: 11
                    }

                    RowLayout {
                        visible: !!pm.zapretAutotune.running
                        Layout.fillWidth: true; spacing: 10
                        ProgressBar {
                            Layout.fillWidth: true
                            from: 0; to: Math.max(1, pm.zapretAutotune.total || 1)
                            value: pm.zapretAutotune.currentIndex || 0
                        }
                        Label {
                            Layout.maximumWidth: parent.width * 0.55; elide: Text.ElideRight
                            text: (pm.zapretAutotune.currentIndex || 0) + "/" + (pm.zapretAutotune.total || 0)
                                  + (pm.zapretAutotune.currentProfile ? (" — " + pm.zapretAutotune.currentProfile) : "")
                            color: "#8ab8f8"; font.pixelSize: 11
                        }
                    }

                    Item {
                        Layout.fillWidth: true; Layout.fillHeight: true

                        ListView {
                            id: tuneList
                            anchors.fill: parent; clip: true; spacing: 4
                            model: pm.zapretAutotune.results || []
                            ScrollBar.vertical: PmScrollBar {}
                            delegate: Rectangle {
                                width: tuneList.width - 10; height: 32; radius: 4
                                property bool isBest: modelData.profileId === pm.zapretAutotune.bestProfileId
                                color: isBest ? "#132920" : "#202026"
                                border.color: isBest ? "#1de966" : "#2d2d35"
                                ToolTip.visible: rh.hovered && ToolTip.text.length > 0
                                ToolTip.text: modelData.youtubeError || modelData.discordError || (modelData.args || []).join(" ")
                                HoverHandler { id: rh }

                                RowLayout {
                                    anchors.fill: parent; anchors.leftMargin: 10; anchors.rightMargin: 8; spacing: 8
                                    Label {
                                        Layout.fillWidth: true
                                        text: (isBest ? "★ " : "") + root.flavorLabel(modelData.flavor) + " · " + (modelData.name || modelData.profileId || "")
                                        color: "#ffffff"; font.pixelSize: 11; font.bold: isBest; elide: Text.ElideRight
                                    }
                                    Label {
                                        text: (modelData.successPercent || 0) + "%" + (modelData.medianMs ? (" • " + modelData.medianMs + "ms") : "")
                                        color: (modelData.successPercent || 0) >= 75 ? "#1de966" : ((modelData.successPercent || 0) >= 40 ? "#fbbf24" : "#ef5350")
                                        font.pixelSize: 10; font.family: "monospace"
                                    }
                                    Label {
                                        visible: (pm.zapretAutotune.targets || []).indexOf("youtube") >= 0
                                        text: "YT " + (modelData.youtubeOk ? "✓" : "✗")
                                        color: modelData.youtubeOk ? "#1de966" : "#ef5350"; font.pixelSize: 11; font.bold: true
                                    }
                                    Label {
                                        visible: (pm.zapretAutotune.targets || []).indexOf("youtube") >= 0
                                        text: "Vid " + (modelData.videoOk ? "✓" : "✗")
                                        color: modelData.videoOk ? "#1de966" : "#8e8e98"; font.pixelSize: 10
                                        ToolTip.visible: vidRowMa.containsMouse
                                        ToolTip.text: pm.isRu ? "Видео-CDN YouTube (redirector.googlevideo.com)" : "YouTube Video CDN (redirector.googlevideo.com)"
                                        MouseArea { id: vidRowMa; anchors.fill: parent; hoverEnabled: true; acceptedButtons: Qt.NoButton }
                                    }
                                    Label {
                                        visible: (pm.zapretAutotune.targets || []).indexOf("youtube") >= 0 && !!modelData.youtubeOk
                                        text: "16K " + (modelData.cap16kOk ? "✓" : "✗")
                                        color: modelData.cap16kOk ? "#1de966" : "#fbbf24"; font.pixelSize: 10
                                        ToolTip.visible: capRowMa.containsMouse
                                        ToolTip.text: pm.isRu ? "Проверка обхода ограничения ТСПУ 16 КБ" : "16 KiB DPI cap bypass check"
                                        MouseArea { id: capRowMa; anchors.fill: parent; hoverEnabled: true; acceptedButtons: Qt.NoButton }
                                    }
                                    Label {
                                        visible: (pm.zapretAutotune.targets || []).indexOf("discord") >= 0
                                        text: "DC " + (modelData.discordOk ? "✓" : "✗")
                                        color: modelData.discordOk ? "#1de966" : "#ef5350"; font.pixelSize: 11; font.bold: true
                                    }
                                    Label {
                                        visible: (pm.zapretAutotune.targets || []).indexOf("discord") >= 0 && !!modelData.discordOk
                                        text: (pm.isRu ? "Голос " : "Voice ") + (modelData.voiceMs ? "✓" : "—")
                                        color: modelData.voiceMs ? "#1de966" : "#8e8e98"; font.pixelSize: 10
                                        ToolTip.visible: voiceRowMa.containsMouse
                                        ToolTip.text: modelData.voiceMs
                                            ? ((pm.isRu ? "WebRTC/STUN голос пройден (" : "WebRTC/STUN voice passed (") + modelData.voiceMs + " ms)")
                                            : (modelData.voiceError || (pm.isRu ? "UDP-голос не подтверждён" : "UDP voice not confirmed"))
                                        MouseArea { id: voiceRowMa; anchors.fill: parent; hoverEnabled: true; acceptedButtons: Qt.NoButton }
                                    }
                                    Rectangle {
                                        visible: root.canAssignPerApp(modelData.flavor)
                                        enabled: !pm.zapretAutotune.running && (modelData.youtubeOk || modelData.discordOk)
                                        opacity: enabled ? 1.0 : 0.4
                                        height: 22; radius: 4; width: forAppLbl.implicitWidth + 12
                                        color: "#202c40"; border.color: "#486898"
                                        Label { id: forAppLbl; anchors.centerIn: parent; text: pm.isRu ? "Для прил." : "For app"; color: "#a5ccff"; font.pixelSize: 10 }
                                        MouseArea {
                                            anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                            onClicked: {
                                                assignPopup.profileId = modelData.profileId
                                                assignPopup.profileName = modelData.name || modelData.profileId
                                                assignPopup.flavor = modelData.flavor || root.currentFlavor()
                                                assignPopup.fromAutotune = true
                                                assignPopup.open()
                                            }
                                        }
                                    }
                                    Rectangle {
                                        enabled: !pm.zapretAutotune.running && (modelData.youtubeOk || modelData.discordOk)
                                        opacity: enabled ? 1.0 : 0.4
                                        height: 22; radius: 4; width: apLbl.implicitWidth + 12
                                        color: pm.zapretStatus.running && pm.zapretStatus.activeProfileId === modelData.profileId ? "#153d26" : "#173b66"
                                        border.color: pm.zapretStatus.running && pm.zapretStatus.activeProfileId === modelData.profileId ? "#1de966" : "#4e97fa"
                                        Label {
                                            id: apLbl; anchors.centerIn: parent
                                            text: pm.zapretStatus.running && pm.zapretStatus.activeProfileId === modelData.profileId
                                                ? (pm.isRu ? "Активна" : "Active") : (pm.isRu ? "Выбрать" : "Apply")
                                            color: "#ffffff"; font.pixelSize: 10; font.bold: true
                                        }
                                        MouseArea {
                                            anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                            onClicked: pm.selectZapretProfile(modelData.profileId, modelData.flavor || root.currentFlavor(), true)
                                        }
                                    }
                                }
                            }
                        }
                        PmWheelHelper { anchors.fill: tuneList; flickable: tuneList }

                        Label {
                            anchors.centerIn: parent
                            visible: tuneList.count === 0
                            width: Math.min(460, parent.width - 32)
                            horizontalAlignment: Text.AlignHCenter; wrapMode: Text.WordWrap
                            color: "#6b6b76"; font.pixelSize: 12
                            text: pm.isRu
                                ? "Нажмите «Подобрать стратегию» — быстрый 2-этапный тест проверит YouTube, Video CDN и Discord и сохранит галочки во вкладке «Матрица стратегий»."
                                : "Click \"Find Best Strategy\" to benchmark YouTube, Video CDN & Discord and save checkmarks to the Strategy Matrix tab."
                        }
                    }
                }
            }
        }

        // ============================================================
        // TAB 1: STRATEGY MATRIX (ALL STRATEGIES + PERSISTED CHECKMARKS)
        // ============================================================
        Rectangle {
            visible: root.activeTab === 1
            Layout.fillWidth: true
            Layout.fillHeight: true
            radius: 6
            color: "#18181c"
            border.color: "#2a2a30"

            ColumnLayout {
                anchors.fill: parent; anchors.margins: 12
                spacing: 8

                // Filters toolbar (Flow so nothing clips)
                Flow {
                    Layout.fillWidth: true
                    spacing: 8

                    Row {
                        spacing: 4
                        Repeater {
                            model: [
                                { id: "all", label: pm.isRu ? "Все" : "All" },
                                { id: "working", label: pm.isRu ? "✓ YT + DC" : "✓ YT + DC" },
                                { id: "yt", label: "✓ YouTube" },
                                { id: "dc", label: "✓ Discord" },
                                { id: "checked", label: pm.isRu ? "Проверенные" : "Checked" }
                            ]
                            delegate: Rectangle {
                                height: 24; radius: 4; width: cfLbl.implicitWidth + 12
                                color: root.checkFilter === modelData.id ? "#153629" : "#222228"
                                border.color: root.checkFilter === modelData.id ? "#2ab878" : "#32323a"
                                Label { id: cfLbl; anchors.centerIn: parent; text: modelData.label; color: root.checkFilter === modelData.id ? "#ffffff" : "#a8a8b2"; font.pixelSize: 10; font.bold: root.checkFilter === modelData.id }
                                MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.checkFilter = modelData.id }
                            }
                        }
                    }

                    Row {
                        spacing: 4
                        Repeater {
                            model: [
                                { id: "all", label: pm.isRu ? "Все движки" : "All Engines" },
                                { id: "native", label: "Rust DPI" },
                                { id: "byedpi", label: "ByeDPI" },
                                { id: "zapret2", label: "Zapret v2" },
                                { id: "flowseal", label: "Flowseal" }
                            ]
                            delegate: Rectangle {
                                height: 24; radius: 4; width: flfLbl.implicitWidth + 12
                                color: root.flavorFilter === modelData.id ? "#173b66" : "#222228"
                                border.color: root.flavorFilter === modelData.id ? "#4e97fa" : "#32323a"
                                Label { id: flfLbl; anchors.centerIn: parent; text: modelData.label; color: root.flavorFilter === modelData.id ? "#ffffff" : "#a8a8b2"; font.pixelSize: 10; font.bold: root.flavorFilter === modelData.id }
                                MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.flavorFilter = modelData.id }
                            }
                        }
                    }

                    TextField {
                        width: 180; implicitHeight: 26
                        placeholderText: pm.isRu ? "Поиск стратегии..." : "Search..."
                        text: root.profileSearch
                        onTextChanged: root.profileSearch = text
                        color: "#e8e8ee"; placeholderTextColor: "#6e6e78"; font.pixelSize: 11
                        background: Rectangle { color: "#121216"; radius: 4; border.color: "#2c2c34" }
                    }

                    Rectangle {
                        height: 26; radius: 4; width: addProfLbl.implicitWidth + 14
                        color: "#1a3048"; border.color: "#4e97fa"
                        Label { id: addProfLbl; anchors.centerIn: parent; text: pm.isRu ? "+ Своя" : "+ Custom"; color: "#ffffff"; font.pixelSize: 10; font.bold: true }
                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.openNewProfileDrawer() }
                    }

                    Rectangle {
                        visible: root.checkedCount() > 0
                        height: 26; radius: 4; width: clrChkLbl.implicitWidth + 14
                        color: "#2a2022"; border.color: "#5c3438"
                        Label { id: clrChkLbl; anchors.centerIn: parent; text: pm.isRu ? "Сбросить проверки" : "Clear Checks"; color: "#e8a0a0"; font.pixelSize: 10 }
                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: pm.clearZapretChecks() }
                    }
                }

                // Inline custom strategy editor drawer
                Rectangle {
                    visible: root.showEditorDrawer
                    Layout.fillWidth: true
                    implicitHeight: editorCol.implicitHeight + 16
                    radius: 5; color: "#121318"; border.color: "#385278"

                    ColumnLayout {
                        id: editorCol
                        anchors.fill: parent; anchors.margins: 8; spacing: 6
                        RowLayout {
                            Layout.fillWidth: true; spacing: 8
                            TextField {
                                Layout.fillWidth: true; implicitHeight: 26
                                placeholderText: pm.isRu ? "Название стратегии" : "Strategy name"
                                text: root.editName; onTextChanged: root.editName = text
                                color: "#ffffff"; placeholderTextColor: "#6e6e78"; font.pixelSize: 11
                                background: Rectangle { color: "#1c1c22"; radius: 4; border.color: "#34343e" }
                            }
                            Rectangle {
                                height: 26; radius: 4; width: edFlLbl.implicitWidth + 14
                                color: "#222632"; border.color: "#4e97fa"
                                Label { id: edFlLbl; anchors.centerIn: parent; text: root.flavorLabel(root.editFlavor); color: "#ffffff"; font.pixelSize: 11 }
                                MouseArea {
                                    anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                    onClicked: root.editFlavor = (root.editFlavor === "native" ? "byedpi" : (root.editFlavor === "byedpi" ? "zapret2" : (root.editFlavor === "zapret2" ? "flowseal" : "native")))
                                }
                            }
                        }
                        RowLayout {
                            Layout.fillWidth: true; spacing: 8
                            TextField {
                                Layout.fillWidth: true; implicitHeight: 26; placeholderText: "TCP ports (e.g. 80,443)"
                                text: root.editTcpPorts; onTextChanged: root.editTcpPorts = text
                                color: "#e8e8ee"; placeholderTextColor: "#6e6e78"; font.pixelSize: 11
                                background: Rectangle { color: "#1c1c22"; radius: 4; border.color: "#34343e" }
                            }
                            TextField {
                                Layout.fillWidth: true; implicitHeight: 26; placeholderText: "UDP ports (e.g. 443,50000-50100)"
                                text: root.editUdpPorts; onTextChanged: root.editUdpPorts = text
                                color: "#e8e8ee"; placeholderTextColor: "#6e6e78"; font.pixelSize: 11
                                background: Rectangle { color: "#1c1c22"; radius: 4; border.color: "#34343e" }
                            }
                        }
                        TextField {
                            Layout.fillWidth: true; implicitHeight: 28
                            placeholderText: pm.isRu ? "Аргументы ciadpi / nfqws2 / winws2" : "ciadpi / nfqws2 / winws2 arguments"
                            text: root.editArgs; onTextChanged: root.editArgs = text
                            color: "#e8e8ee"; placeholderTextColor: "#6e6e78"; font.pixelSize: 11; font.family: "monospace"
                            background: Rectangle { color: "#1c1c22"; radius: 4; border.color: "#34343e" }
                        }
                        RowLayout {
                            Layout.fillWidth: true; spacing: 8
                            TextField {
                                Layout.fillWidth: true; implicitHeight: 26; placeholderText: pm.isRu ? "Описание" : "Description"
                                text: root.editDesc; onTextChanged: root.editDesc = text
                                color: "#e8e8ee"; placeholderTextColor: "#6e6e78"; font.pixelSize: 11
                                background: Rectangle { color: "#1c1c22"; radius: 4; border.color: "#34343e" }
                            }
                            Rectangle {
                                height: 26; radius: 4; width: saveEdLbl.implicitWidth + 16; color: "#153d26"; border.color: "#1de966"
                                Label { id: saveEdLbl; anchors.centerIn: parent; text: pm.isRu ? "Сохранить" : "Save"; color: "#ffffff"; font.pixelSize: 11; font.bold: true }
                                MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.saveEditorProfile() }
                            }
                            Rectangle {
                                height: 26; radius: 4; width: cancelEdLbl.implicitWidth + 14; color: "#26262e"; border.color: "#3c3c44"
                                Label { id: cancelEdLbl; anchors.centerIn: parent; text: pm.isRu ? "Отмена" : "Cancel"; color: "#cacaca"; font.pixelSize: 11 }
                                MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.showEditorDrawer = false }
                            }
                        }
                    }
                }

                // Matrix List
                Item {
                    Layout.fillWidth: true; Layout.fillHeight: true

                    ListView {
                        id: matrixList
                        anchors.fill: parent; clip: true; spacing: 6
                        model: root.filteredProfiles()
                        ScrollBar.vertical: PmScrollBar {}

                        delegate: Rectangle {
                            width: matrixList.width - 10
                            height: 62
                            radius: 5
                            property var chk: modelData.lastCheck || null
                            property bool isActive: pm.zapretStatus.running && pm.zapretStatus.activeProfileId === modelData.id
                            property bool isChecking: pm.zapretCheckingId === modelData.id
                            color: isActive ? "#132338" : "#202026"
                            border.color: isActive ? "#4e97fa" : (chk && chk.youtubeOk && chk.discordOk ? "#1f5a38" : "#2e2e36")

                            RowLayout {
                                anchors.fill: parent; anchors.leftMargin: 12; anchors.rightMargin: 10; spacing: 10

                                ColumnLayout {
                                    Layout.fillWidth: true; spacing: 3
                                    RowLayout {
                                        Layout.fillWidth: true; spacing: 6
                                        Label {
                                            text: modelData.name || modelData.id || ""
                                            color: "#ffffff"; font.pixelSize: 12; font.bold: true
                                            elide: Text.ElideRight; Layout.maximumWidth: 320
                                        }
                                        Rectangle {
                                            height: 16; radius: 3; width: tagLbl.implicitWidth + 10
                                            color: modelData.flavor === "native" ? "#3b2316" : (modelData.flavor === "byedpi" ? "#153629" : (modelData.flavor === "flowseal" ? "#2e233b" : "#1c2d3f"))
                                            border.color: modelData.flavor === "native" ? "#f97316" : (modelData.flavor === "byedpi" ? "#2ab878" : (modelData.flavor === "flowseal" ? "#8b63c7" : "#3a5a80"))
                                            Label {
                                                id: tagLbl; anchors.centerIn: parent
                                                text: root.flavorLabel(modelData.flavor)
                                                color: "#d8d8e6"; font.pixelSize: 9; font.bold: true
                                            }
                                        }
                                        Label {
                                            text: chk ? root.formatCheckedAgo(chk.checkedAt) : (pm.isRu ? "не проверялась" : "untested")
                                            color: "#6e6e7a"; font.pixelSize: 10
                                        }
                                    }
                                    Label {
                                        Layout.fillWidth: true
                                        text: modelData.description || modelData.sourceFile || ((modelData.args || []).join(" "))
                                        color: "#8e8e98"; font.pixelSize: 10; elide: Text.ElideRight
                                    }
                                }

                                // Checkmark Badges: YouTube / Video / Discord / %
                                Row {
                                    spacing: 6
                                    Rectangle {
                                        height: 22; radius: 4; width: ytBadge.implicitWidth + 10
                                        color: !chk ? "#1c1c22" : (chk.youtubeOk ? "#133522" : "#3a1b1b")
                                        border.color: !chk ? "#30303a" : (chk.youtubeOk ? "#1de966" : "#ef5350")
                                        Label {
                                            id: ytBadge; anchors.centerIn: parent; font.pixelSize: 10; font.bold: !!chk
                                            text: !chk ? "YT —" : (chk.youtubeOk ? ("YT ✓" + (chk.youtubeMs ? (" " + chk.youtubeMs + "ms") : "")) : "YT ✗")
                                            color: !chk ? "#7e7e8a" : (chk.youtubeOk ? "#1de966" : "#ff8a80")
                                        }
                                    }
                                    Rectangle {
                                        height: 22; radius: 4; width: vidBadge.implicitWidth + 10
                                        color: !chk ? "#1c1c22" : (chk.videoOk ? "#133522" : "#26262e")
                                        border.color: !chk ? "#30303a" : (chk.videoOk ? "#1de966" : "#444450")
                                        Label {
                                            id: vidBadge; anchors.centerIn: parent; font.pixelSize: 10
                                            text: !chk ? "Vid —" : (chk.videoOk ? "Vid ✓" : "Vid ✗")
                                            color: !chk ? "#7e7e8a" : (chk.videoOk ? "#1de966" : "#9e9ea6")
                                        }
                                        ToolTip.visible: vidBadgeMa.containsMouse
                                        ToolTip.text: pm.isRu ? "Видео-CDN YouTube (redirector.googlevideo.com)" : "YouTube Video CDN (redirector.googlevideo.com)"
                                        MouseArea { id: vidBadgeMa; anchors.fill: parent; hoverEnabled: true; acceptedButtons: Qt.NoButton }
                                    }
                                    Rectangle {
                                        height: 22; radius: 4; width: dcBadge.implicitWidth + 10
                                        color: !chk ? "#1c1c22" : (chk.discordOk ? "#133522" : "#3a1b1b")
                                        border.color: !chk ? "#30303a" : (chk.discordOk ? "#1de966" : "#ef5350")
                                        Label {
                                            id: dcBadge; anchors.centerIn: parent; font.pixelSize: 10; font.bold: !!chk
                                            text: !chk ? "DC —" : (chk.discordOk ? ("DC ✓" + (chk.discordMs ? (" " + chk.discordMs + "ms") : "")) : "DC ✗")
                                            color: !chk ? "#7e7e8a" : (chk.discordOk ? "#1de966" : "#ff8a80")
                                        }
                                    }
                                    Rectangle {
                                        visible: !!(chk && chk.cap16kOk)
                                        height: 22; radius: 4; width: c16Badge.implicitWidth + 10
                                        color: "#133522"; border.color: "#1de966"
                                        Label { id: c16Badge; anchors.centerIn: parent; text: "16K ✓"; color: "#1de966"; font.pixelSize: 10 }
                                    }
                                    Rectangle {
                                        visible: !!(chk && chk.quicOk)
                                        height: 22; radius: 4; width: qBadge.implicitWidth + 10
                                        color: "#133522"; border.color: "#1de966"
                                        Label { id: qBadge; anchors.centerIn: parent; text: "QUIC ✓"; color: "#1de966"; font.pixelSize: 10 }
                                    }
                                }

                                // Row actions
                                Row {
                                    spacing: 5
                                    Rectangle {
                                        height: 24; radius: 4; width: testOneLbl.implicitWidth + 12
                                        enabled: pm.zapretCheckingId === "" && !pm.zapretAutotune.running
                                        opacity: enabled || isChecking ? 1.0 : 0.45
                                        color: isChecking ? "#1b3352" : "#24242c"; border.color: isChecking ? "#4e97fa" : "#383844"
                                        Label {
                                            id: testOneLbl; anchors.centerIn: parent
                                            text: isChecking ? "…" : (pm.isRu ? "Тест" : "Test")
                                            color: "#89b7ff"; font.pixelSize: 10
                                        }
                                        MouseArea {
                                            anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                            onClicked: pm.checkZapretProfile(modelData.id, modelData.flavor, true, true, false)
                                        }
                                    }
                                    Rectangle {
                                        visible: root.canAssignPerApp(modelData.flavor)
                                        height: 24; radius: 4; width: appAssLbl.implicitWidth + 12
                                        color: "#202c40"; border.color: "#486898"
                                        Label { id: appAssLbl; anchors.centerIn: parent; text: pm.isRu ? "Для прил." : "For app"; color: "#a5ccff"; font.pixelSize: 10 }
                                        MouseArea {
                                            anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                            onClicked: {
                                                assignPopup.profileId = modelData.id
                                                assignPopup.profileName = modelData.name || modelData.id
                                                assignPopup.flavor = modelData.flavor
                                                assignPopup.fromAutotune = false
                                                assignPopup.open()
                                            }
                                        }
                                    }
                                    Rectangle {
                                        height: 24; radius: 4; width: edBtnLbl.implicitWidth + 10
                                        color: "#26262e"; border.color: "#383842"
                                        Label { id: edBtnLbl; anchors.centerIn: parent; text: "✎"; color: "#cacaca"; font.pixelSize: 11 }
                                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.openEditProfileDrawer(modelData) }
                                    }
                                    Rectangle {
                                        visible: !modelData.builtin && !modelData.sourceFile
                                        height: 24; radius: 4; width: 22
                                        color: "#3a1d1d"; border.color: "#ef5350"
                                        Label { anchors.centerIn: parent; text: "×"; color: "#ff9a9a"; font.pixelSize: 12; font.bold: true }
                                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: pm.deleteZapretProfile(modelData.id) }
                                    }
                                    Rectangle {
                                        height: 24; radius: 4; width: useBtnLbl.implicitWidth + 14
                                        color: isActive ? "#153d26" : "#173b66"
                                        border.color: isActive ? "#1de966" : "#4e97fa"
                                        Label {
                                            id: useBtnLbl; anchors.centerIn: parent
                                            text: isActive ? (pm.isRu ? "Активна" : "Active") : (pm.isRu ? "Глобально" : "Global")
                                            color: "#ffffff"; font.pixelSize: 10; font.bold: true
                                        }
                                        MouseArea {
                                            anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                            onClicked: pm.selectZapretProfile(modelData.id, modelData.flavor, true)
                                        }
                                    }
                                }
                            }
                        }
                    }
                    PmWheelHelper { anchors.fill: matrixList; flickable: matrixList }
                }
            }
        }

        // ============================================================
        // TAB 2: PER-APP MULTI-BYPASS MANAGEMENT
        // ============================================================
        Rectangle {
            visible: root.activeTab === 2
            Layout.fillWidth: true
            Layout.fillHeight: true
            radius: 6
            color: "#18181c"
            border.color: "#2a2a30"

            ColumnLayout {
                anchors.fill: parent; anchors.margins: 12
                spacing: 10

                RowLayout {
                    Layout.fillWidth: true
                    ColumnLayout {
                        Layout.fillWidth: true; spacing: 2
                        Label { text: pm.isRu ? "Независимые обходы для приложений" : "Independent Per-App Bypasses"; color: "#ffffff"; font.pixelSize: 14; font.bold: true }
                        Label {
                            Layout.fillWidth: true; wrapMode: Text.WordWrap; color: "#8e8e98"; font.pixelSize: 11
                            text: pm.isRu
                                ? "Можно одновременно запустить разные стратегии для разных программ (например, одну для Discord, другую для браузера)."
                                : "Run different strategies simultaneously for different apps (e.g. one for Discord, another for your browser)."
                        }
                    }
                    Rectangle {
                        height: 30; radius: 5; width: addAppBtnLbl.implicitWidth + 18
                        color: "#173b66"; border.color: "#4e97fa"
                        Label { id: addAppBtnLbl; anchors.centerIn: parent; text: pm.isRu ? "+ Добавить обход" : "+ Add App Bypass"; color: "#ffffff"; font.pixelSize: 11; font.bold: true }
                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: addAppBypassPopup.open() }
                    }
                }

                Rectangle {
                    Layout.fillWidth: true
                    visible: (pm.zapretStatus.perAppIsolation || "") === "global-only"
                    radius: 6; color: "#1ff59e0b"; border.color: "#44f59e0b"
                    implicitHeight: winWarnLabel.implicitHeight + 14
                    Label {
                        id: winWarnLabel; anchors.fill: parent; anchors.margins: 7; wrapMode: Text.WordWrap
                        color: "#fbbf24"; font.pixelSize: 11
                        text: pm.isRu
                            ? "В режиме WinDivert установленный winws2 не поддерживает --applist. Переключитесь на ByeDPI (Userspace), чтобы запускать несколько обходов одновременно на Windows."
                            : "Installed winws2 does not support --applist. Switch to ByeDPI (Userspace) to run multiple per-app bypasses simultaneously on Windows."
                    }
                }

                Item {
                    Layout.fillWidth: true; Layout.fillHeight: true
                    ListView {
                        id: appOvrList
                        anchors.fill: parent; clip: true; spacing: 6
                        model: root.overriddenApps()
                        ScrollBar.vertical: PmScrollBar {}

                        delegate: Rectangle {
                            width: appOvrList.width - 10; height: 54; radius: 5
                            color: "#202026"; border.color: "#2e2e36"

                            RowLayout {
                                anchors.fill: parent; anchors.leftMargin: 12; anchors.rightMargin: 10; spacing: 10
                                ColumnLayout {
                                    Layout.fillWidth: true; spacing: 2
                                    Label { text: modelData.name || modelData.id || ""; color: "#ffffff"; font.pixelSize: 12; font.bold: true; elide: Text.ElideRight }
                                    Label {
                                        property string zMode: modelData.zapretMode || "default"
                                        property string zProf: modelData.zapretProfileName || modelData.zapretProfileId || ""
                                        property string zArgs: modelData.zapretCustomArgs || ""
                                        text: (zMode === "disabled" ? (pm.isRu ? "Обход отключён" : "Bypass disabled")
                                               : (zMode === "enabled" ? (pm.isRu ? "Активен" : "Enabled") : (pm.isRu ? "Авто" : "Auto")))
                                              + (zProf !== "" ? (" • " + zProf) : "")
                                              + (zArgs !== "" ? (" • " + zArgs) : "")
                                        color: zMode === "disabled" ? "#ef5350" : "#8ab8f8"
                                        font.pixelSize: 11; elide: Text.ElideRight; Layout.fillWidth: true
                                    }
                                }
                                Rectangle {
                                    height: 24; radius: 4; width: detLbl.implicitWidth + 14
                                    color: "#202c40"; border.color: "#486898"
                                    Label { id: detLbl; anchors.centerIn: parent; text: pm.isRu ? "Открыть" : "Open"; color: "#a5ccff"; font.pixelSize: 10 }
                                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.openApp(modelData.key) }
                                }
                                Rectangle {
                                    height: 24; radius: 4; width: clrLbl.implicitWidth + 14
                                    color: "#3a1d1d"; border.color: "#ef5350"
                                    Label { id: clrLbl; anchors.centerIn: parent; text: pm.isRu ? "Сброс" : "Reset"; color: "#ff9a9a"; font.pixelSize: 10 }
                                    MouseArea {
                                        anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                        onClicked: {
                                            pm.setAppZapretMode(modelData.key, "default")
                                            pm.setAppZapretProfile(modelData.key, "")
                                            pm.setAppZapretCustomArgs(modelData.key, "")
                                        }
                                    }
                                }
                            }
                        }
                    }
                    PmWheelHelper { anchors.fill: appOvrList; flickable: appOvrList }

                    Label {
                        anchors.centerIn: parent
                        visible: appOvrList.count === 0
                        width: Math.min(420, parent.width - 24)
                        horizontalAlignment: Text.AlignHCenter; wrapMode: Text.WordWrap
                        text: pm.isRu
                            ? "Пока нет отдельных правил.\nНажмите «+ Добавить обход», чтобы назначить приложению собственную стратегию."
                            : "No per-app overrides yet.\nClick \"+ Add App Bypass\" to assign a dedicated strategy to any app."
                        color: "#6b6b76"; font.pixelSize: 12
                    }
                }
            }
        }
    }

    // Windows-only WinDivert conflict warning dialog
    Rectangle {
        anchors.fill: parent
        color: "#cc09090b"
        z: 940
        visible: root.showFirewallWarning
        MouseArea { anchors.fill: parent }

        Rectangle {
            anchors.centerIn: parent
            width: Math.min(parent.width - 60, 460)
            implicitHeight: fwWarningCol.implicitHeight + 36
            radius: 8; color: "#18191e"; border.color: "#ef5350"
            MouseArea { anchors.fill: parent; onClicked: function(m) { m.accepted = true } }

            ColumnLayout {
                id: fwWarningCol
                anchors.fill: parent; anchors.margins: 18; spacing: 12
                Label { Layout.fillWidth: true; text: pm.isRu ? "Отключение фильтра Portmaster" : "Stop Portmaster Firewall"; color: "#ffffff"; font.pixelSize: 15; font.bold: true }
                Label {
                    Layout.fillWidth: true; wrapMode: Text.WordWrap; color: "#b8b8c2"; font.pixelSize: 12
                    text: pm.isRu
                        ? "WinDivert конфликтует с фильтром Portmaster на Windows: при запуске фильтр будет поставлен на паузу и автоматически вернётся после остановки.\n\nРекомендуем «ByeDPI (Userspace)» — работает без конфликта и поддерживает несколько обходов одновременно."
                        : "WinDivert conflicts with the Portmaster firewall on Windows: the firewall will pause while active and resume automatically when stopped.\n\nWe recommend \"ByeDPI (Userspace)\" — no conflict and full multi-app support."
                }
                RowLayout {
                    Layout.fillWidth: true; spacing: 8
                    Item { Layout.fillWidth: true }
                    Rectangle {
                        height: 30; radius: 4; color: "#25262e"; implicitWidth: fwCancelLbl.implicitWidth + 18
                        Label { id: fwCancelLbl; anchors.centerIn: parent; text: pm.isRu ? "Отмена" : "Cancel"; color: "#cacaca"; font.pixelSize: 11 }
                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.showFirewallWarning = false }
                    }
                    Rectangle {
                        height: 30; radius: 4; color: "#a13a3a"; implicitWidth: fwConfirmLbl.implicitWidth + 20
                        Label { id: fwConfirmLbl; anchors.centerIn: parent; text: pm.isRu ? "Запустить всё равно" : "Start Anyway"; color: "#ffffff"; font.pixelSize: 11; font.bold: true }
                        MouseArea {
                            anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                            onClicked: { root.showFirewallWarning = false; root.startSelected() }
                        }
                    }
                }
            }
        }
    }
}
