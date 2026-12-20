import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

Item {
    id: root
    signal openApp(string appKey)

    property string flavorFilter: "all"
    property string profileSearch: ""
    property bool showEditorDrawer: false
    property string editId: ""
    property string editName: ""
    property string editFlavor: "zapret2"
    property string editDesc: ""
    property string editTcpPorts: "80,443"
    property string editUdpPorts: "443,19294-19344,50000-50100"
    property string editArgs: ""

    property bool tuneYoutube: true
    property bool tuneDiscord: true
    property bool tuneAutoApply: true
    property string tuneMode: "byebyedpi"
    property bool showFirewallWarning: false

    function currentFlavor() {
        var f = (pm.zapretStatus.flavor || "zapret2").toString().toLowerCase()
        if (f === "byedpi" || f === "ciadpi") return "byedpi"
        return f === "flowseal" ? "flowseal" : "zapret2"
    }

    function updateInfo(flavor) {
        var upd = pm.zapretUpdates || ({})
        return upd[flavor] || ({})
    }

    function openNewProfileDrawer() {
        root.editId = ""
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
        var isBuiltin = !!prof.builtin
        root.editId = isBuiltin ? "" : (prof.id || "")
        root.editName = isBuiltin ? ((prof.name || prof.id) + " (Custom)") : (prof.name || "")
        root.editFlavor = (prof.flavor || "zapret2").toString().toLowerCase()
        root.editDesc = prof.description || ""
        root.editTcpPorts = prof.tcpPorts || "80,443"
        root.editUdpPorts = prof.udpPorts || "443"
        var arr = prof.args || []
        var formatted = []
        for (var i = 0; i < arr.length; i++) {
            var tok = String(arr[i])
            if (/\s/.test(tok)) {
                formatted.push('"' + tok.replace(/"/g, '\\"') + '"')
            } else {
                formatted.push(tok)
            }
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
                    if (nextCh === '"' || nextCh === "\\") {
                        cur += nextCh
                        i++
                        continue
                    }
                }
                if (ch === quote) {
                    quote = ""
                } else {
                    cur += ch
                }
                inToken = true
            } else if (ch === '"' || ch === "'") {
                quote = ch
                inToken = true
            } else if (/\s/.test(ch)) {
                if (inToken) {
                    out.push(cur)
                    cur = ""
                    inToken = false
                }
            } else {
                cur += ch
                inToken = true
            }
        }
        if (inToken) out.push(cur)
        return out
    }

    function saveEditorProfile() {
        var nm = root.editName.trim()
        if (nm === "") return
        var argsArr = tokenizeArgs(root.editArgs.trim())
        var payload = {
            id: root.editId.trim(),
            name: nm,
            flavor: root.editFlavor,
            description: root.editDesc.trim(),
            tcpPorts: root.editTcpPorts.trim() || "80,443",
            udpPorts: root.editUdpPorts.trim() || "443",
            args: argsArr,
            builtin: false
        }
        pm.saveZapretProfile(payload)
        root.showEditorDrawer = false
    }

    function filteredProfiles() {
        var src = pm.zapretProfiles || []
        var q = root.profileSearch.toLowerCase().trim()
        var fl = root.flavorFilter
        var out = []
        for (var i = 0; i < src.length; i++) {
            var p = src[i]
            var pf = (p.flavor || "zapret2").toString().toLowerCase()
            if (fl !== "all" && pf !== fl) continue
            if (q !== "") {
                var hay = ((p.name || "") + " " + (p.id || "") + " " + (p.description || "") + " " + (p.sourceFile || "")).toLowerCase()
                if (hay.indexOf(q) < 0) continue
            }
            out.push(p)
        }
        return out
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

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: 18
        spacing: 12

        // 1. Header & Flavor / Binary Toolbar
        Rectangle {
            Layout.fillWidth: true
            height: 62
            radius: 6
            color: "#18181c"
            border.color: pm.zapretStatus.running ? "#1f5a38" : "#2a2a30"

            RowLayout {
                anchors.fill: parent
                anchors.leftMargin: 16
                anchors.rightMargin: 16
                spacing: 10

                // Status indicator + title
                ColumnLayout {
                    spacing: 2
                    Row {
                        spacing: 8
                        Rectangle {
                            anchors.verticalCenter: parent.verticalCenter
                            width: 9; height: 9; radius: 5
                            color: pm.zapretStatus.running ? "#1de966" : "#6b6b76"
                        }
                        Label {
                            text: pm.isRu ? "Zapret обход DPI" : "Zapret DPI Bypass"
                            color: "#ffffff"; font.pixelSize: 16; font.bold: true
                        }
                        Rectangle {
                            anchors.verticalCenter: parent.verticalCenter
                            height: 20; radius: 4
                            width: stLbl.implicitWidth + 12
                            color: pm.zapretStatus.running ? "#133522" : "#24242a"
                            border.color: pm.zapretStatus.running ? "#1de966" : "#3a3a42"
                            Label {
                                id: stLbl
                                anchors.centerIn: parent
                                text: pm.zapretStatus.running
                                    ? (pm.isRu ? "АКТИВЕН" : "ACTIVE")
                                    : (pm.isRu ? "ОСТАНОВЛЕН" : "STOPPED")
                                color: pm.zapretStatus.running ? "#1de966" : "#9e9ea6"
                                font.pixelSize: 10; font.bold: true
                            }
                        }
                    }
                    Label {
                        property string profNm: pm.zapretStatus.activeProfileName || pm.zapretStatus.activeProfileId || "—"
                        property string bdTag: pm.zapretStatus.byedpiVersion || ""
                        property string z2Tag: pm.zapretStatus.zapret2Version || ""
                        property string fsTag: pm.zapretStatus.flowsealVersion || ""
                        property string isoText: pm.zapretStatus.perAppIsolation === "byedpi-proxy"
                            ? (pm.isRu ? "userspace-прокси" : "userspace proxy")
                            : (pm.zapretStatus.perAppIsolation || "")
                        text: profNm
                              + (bdTag !== "" ? (" • ByeDPI " + bdTag) : "")
                              + (z2Tag !== "" ? (" • z2 " + z2Tag) : "")
                              + (fsTag !== "" ? (" • Flowseal " + fsTag) : "")
                              + (isoText !== "" ? (" • " + isoText) : "")
                        color: "#8e8e98"
                        font.pixelSize: 11
                        elide: Text.ElideRight
                        Layout.maximumWidth: 460
                    }
                }

                Item { Layout.fillWidth: true }

                // Flavor switcher: ByeDPI (Userspace) vs Zapret v2 vs Flowseal (Windows)
                Row {
                    spacing: 4
                    Repeater {
                        model: [
                            { id: "byedpi", label: "ByeDPI (Userspace)", winOnly: false },
                            { id: "zapret2", label: "Zapret v2", winOnly: false },
                            { id: "flowseal", label: "Flowseal (Win)", winOnly: true }
                        ]
                        delegate: Rectangle {
                            property bool active: root.currentFlavor() === modelData.id
                            property bool unsupported: modelData.winOnly && !pm.zapretStatus.supportsFlowseal
                            height: 28; radius: 4
                            width: flLbl.implicitWidth + 14
                            opacity: unsupported ? 0.55 : 1.0
                            color: active ? "#173b66" : "#222228"
                            border.color: active ? "#4e97fa" : "#34343c"
                            ToolTip.visible: flMa.containsMouse
                            ToolTip.text: unsupported
                                ? (pm.isRu ? "Flowseal работает только на Windows; пресеты доступны для просмотра" : "Flowseal binaries run on Windows only")
                                : (modelData.id === "byedpi"
                                    ? (pm.isRu ? "Работает в user-space без WinDivert и не конфликтует с фильтром Portmaster" : "Runs in userspace without WinDivert; works alongside the Portmaster firewall")
                                    : modelData.label)
                            Label {
                                id: flLbl; anchors.centerIn: parent
                                text: modelData.label
                                color: active ? "#ffffff" : "#b8b8c2"
                                font.pixelSize: 11; font.bold: active
                            }
                            MouseArea {
                                id: flMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                                onClicked: {
                                    pm.updateSetting("zapret/flavor", modelData.id)
                                    root.flavorFilter = modelData.id
                                }
                            }
                        }
                    }
                }

                // Start / Stop button
                Rectangle {
                    height: 30; radius: 5
                    width: runBtnLbl.implicitWidth + 20
                    color: pm.zapretStatus.running ? "#4a1b1b" : "#153d26"
                    border.color: pm.zapretStatus.running ? "#ef5350" : "#1de966"
                    Label {
                        id: runBtnLbl; anchors.centerIn: parent
                        text: pm.zapretStatus.running
                            ? (pm.isRu ? "Остановить" : "Stop")
                            : (pm.isRu ? "Запустить" : "Start")
                        color: "#ffffff"; font.pixelSize: 11; font.bold: true
                    }
                    MouseArea {
                        anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                        onClicked: {
                            if (pm.zapretStatus.running) {
                                pm.stopZapret()
                            } else if (!!pm.zapretStatus.windowsFirewallActive) {
                                root.showFirewallWarning = true
                            } else {
                                pm.startZapret()
                            }
                        }
                    }
                }

                // Restart button
                Rectangle {
                    visible: !!pm.zapretStatus.running
                    height: 30; radius: 5
                    width: rstLbl.implicitWidth + 16
                    color: rstMa.containsMouse ? "#2e2e36" : "#24242a"
                    border.color: "#383842"
                    Label {
                        id: rstLbl; anchors.centerIn: parent
                        text: pm.isRu ? "Перезапуск" : "Restart"
                        color: "#e2e2e8"; font.pixelSize: 11
                    }
                    MouseArea {
                        id: rstMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                        onClicked: pm.restartZapret()
                    }
                }

                // Download / Update current flavor
                Rectangle {
                    id: dlZapretBtn
                    property var info: root.updateInfo(root.currentFlavor())
                    property bool installed: root.currentFlavor() === "byedpi"
                        ? !!pm.zapretStatus.byedpiInstalled
                        : (root.currentFlavor() === "flowseal" ? !!pm.zapretStatus.flowsealInstalled : !!pm.zapretStatus.zapret2Installed)
                    property bool hasUpd: !!info.updateAvailable
                    height: 30; radius: 5
                    width: dlLbl.implicitWidth + (hasUpd ? 30 : 18)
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
                            width: 14; height: 14; radius: 7
                            color: "#1de966"
                            Label { anchors.centerIn: parent; text: "↑"; color: "#0b1a10"; font.pixelSize: 9; font.bold: true }
                        }
                    }
                    MouseArea {
                        anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                        onClicked: pm.downloadZapret(root.currentFlavor())
                    }
                }

                // Refresh update check
                Rectangle {
                    height: 30; width: 30; radius: 5
                    color: chkMa.containsMouse ? "#2c2c34" : "#222228"
                    border.color: "#36363e"
                    ToolTip.visible: chkMa.containsMouse
                    ToolTip.text: pm.isRu ? "Проверить обновления ByeDPI / Zapret v2 / Flowseal" : "Check GitHub updates for ByeDPI, Zapret v2 & Flowseal"
                    Label { anchors.centerIn: parent; text: "↻"; color: "#cacaca"; font.pixelSize: 14 }
                    MouseArea {
                        id: chkMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                        onClicked: pm.refreshZapretUpdates()
                    }
                }
            }
        }

        // 1.5 Windows Mode Switcher (Portmaster Firewall vs WinDivert Zapret)
        Rectangle {
            visible: !!pm.zapretStatus.supportsFlowseal
            Layout.fillWidth: true
            height: 46
            radius: 6
            color: !!pm.zapretStatus.firewallPausedByZapret ? "#261d14" : "#14201b"
            border.color: !!pm.zapretStatus.firewallPausedByZapret ? "#d97706" : "#1f5a38"

            RowLayout {
                anchors.fill: parent
                anchors.leftMargin: 16
                anchors.rightMargin: 16
                spacing: 12

                Label {
                    text: pm.isRu ? "Режим работы Windows:" : "Windows Mode:"
                    color: "#e8e8ee"; font.pixelSize: 12; font.bold: true
                }

                Row {
                    spacing: 6
                    Rectangle {
                        property bool isPm: (pm.zapretStatus.windowsMode || "portmaster") !== "zapret"
                        height: 28; radius: 5
                        width: pmModeLbl.implicitWidth + 18
                        color: isPm ? "#153d26" : "#222228"
                        border.color: isPm ? "#1de966" : "#3a3a44"
                        Label {
                            id: pmModeLbl; anchors.centerIn: parent
                            text: pm.isRu ? "🛡 Режим Portmaster" : "🛡 Portmaster Mode"
                            color: "#ffffff"; font.pixelSize: 11; font.bold: isPm
                        }
                        MouseArea {
                            anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                            onClicked: pm.setWindowsMode("portmaster")
                        }
                    }
                    Rectangle {
                        property bool isZap: (pm.zapretStatus.windowsMode || "portmaster") === "zapret"
                        height: 28; radius: 5
                        width: zapModeLbl.implicitWidth + 18
                        color: isZap ? "#472c12" : "#222228"
                        border.color: isZap ? "#f59e0b" : "#3a3a44"
                        Label {
                            id: zapModeLbl; anchors.centerIn: parent
                            text: pm.isRu ? "⚡ Режим Zapret (WinDivert)" : "⚡ Zapret Mode (WinDivert)"
                            color: "#ffffff"; font.pixelSize: 11; font.bold: isZap
                        }
                        MouseArea {
                            anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                            onClicked: pm.setWindowsMode("zapret")
                        }
                    }
                }

                Label {
                    Layout.fillWidth: true
                    elide: Text.ElideRight
                    color: !!pm.zapretStatus.firewallPausedByZapret ? "#fbbf24" : "#9ae6b4"
                    font.pixelSize: 11
                    text: !!pm.zapretStatus.firewallPausedByZapret
                        ? (pm.isRu ? "Фаервол Portmaster на паузе, работает WinDivert" : "Portmaster firewall paused; WinDivert is active")
                        : (pm.isRu ? "Фаервол Portmaster активен + ByeDPI (userspace)" : "Portmaster firewall active + ByeDPI (userspace)")
                }
            }
        }

        // 2. Quick Toggles & Release Update Strip
        Rectangle {
            Layout.fillWidth: true
            height: 44
            radius: 6
            color: "#16161a"
            border.color: "#26262c"

            RowLayout {
                anchors.fill: parent
                anchors.leftMargin: 16
                anchors.rightMargin: 16
                spacing: 18

                Row {
                    spacing: 8
                    PmSwitch {
                        anchors.verticalCenter: parent.verticalCenter
                        checked: pm.zapretAutoStart
                        onToggled: pm.updateSetting("zapret/autoStart", checked)
                    }
                    Label {
                        anchors.verticalCenter: parent.verticalCenter
                        text: pm.isRu ? "Автозапуск" : "Auto-Start"
                        color: "#d4d4dc"; font.pixelSize: 12
                    }
                }

                Row {
                    spacing: 8
                    PmSwitch {
                        anchors.verticalCenter: parent.verticalCenter
                        checked: pm.zapretAutoUpdate
                        onToggled: pm.updateSetting("zapret/autoUpdate", checked)
                    }
                    Label {
                        anchors.verticalCenter: parent.verticalCenter
                        text: pm.isRu ? "Автообновление (SHA-256)" : "Auto-Update (SHA-256)"
                        color: "#d4d4dc"; font.pixelSize: 12
                    }
                }

                Row {
                    spacing: 8
                    PmSwitch {
                        anchors.verticalCenter: parent.verticalCenter
                        checked: pm.zapretGameFilter
                        onToggled: pm.updateSetting("zapret/gameFilter", checked)
                    }
                    Label {
                        anchors.verticalCenter: parent.verticalCenter
                        text: pm.isRu ? "Game Filter (1024-65535)" : "Game Filter (1024-65535)"
                        color: "#d4d4dc"; font.pixelSize: 12
                    }
                }

                Row {
                    spacing: 8
                    PmSwitch {
                        anchors.verticalCenter: parent.verticalCenter
                        checked: !!pm.zapretStatus.watchdogEnabled
                        onToggled: pm.setZapretWatchdog(checked, false)
                    }
                    Label {
                        anchors.verticalCenter: parent.verticalCenter
                        text: pm.isRu ? "Watchdog (авто-смена)" : "Watchdog (auto-heal)"
                        color: !!pm.zapretStatus.watchdogEnabled ? "#3df57f" : "#d4d4dc"; font.pixelSize: 12
                    }
                }

                Rectangle {
                    height: 26; radius: 4; color: "#22242c"; border.color: "#363846"
                    implicitWidth: wdCheckLbl.implicitWidth + 16
                    Label {
                        id: wdCheckLbl; anchors.centerIn: parent
                        text: pm.isRu ? "Проверить" : "Check"
                        color: "#89b7ff"; font.pixelSize: 11
                    }
                    MouseArea {
                        anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                        onClicked: pm.setZapretWatchdog(!!pm.zapretStatus.watchdogEnabled, true)
                    }
                }

                Item { Layout.fillWidth: true }

                Label {
                    property var bd: root.updateInfo("byedpi")
                    property var z2: root.updateInfo("zapret2")
                    property var fs: root.updateInfo("flowseal")
                    text: "ByeDPI: " + (bd.latestTag || bd.installedTag || bd.status || "—")
                          + "  |  zapret2: " + (z2.latestTag || z2.installedTag || z2.status || "—")
                          + "  |  Flowseal: " + (fs.latestTag || fs.installedTag || fs.status || "—")
                    color: "#7e7e8a"
                    font.pixelSize: 11
                    font.family: "monospace"
                }
            }
        }

        // 3. YouTube & Discord Auto-Tune Card
        Rectangle {
            Layout.fillWidth: true
            property var tuneResults: pm.zapretAutotune.results || []
            property bool isRunning: !!pm.zapretAutotune.running
            height: Math.min(240, 56 + (isRunning ? 28 : 0) + (tuneResults.length > 0 ? Math.min(138, tuneResults.length * 32 + 12) : 0))
            radius: 6
            color: "#18181c"
            border.color: isRunning ? "#4e97fa" : "#2a2a30"
            clip: true

            ColumnLayout {
                anchors.fill: parent
                anchors.margins: 12
                spacing: 8

                RowLayout {
                    Layout.fillWidth: true
                    spacing: 12

                    Label {
                        text: pm.isRu ? "Автоподбор параметров (YouTube & Discord)" : "Auto-Tune Strategies (YouTube & Discord)"
                        color: "#ffffff"; font.pixelSize: 13; font.bold: true
                    }

                    PmCheckBox {
                        text: "YouTube"
                        checked: root.tuneYoutube
                        enabled: !pm.zapretAutotune.running
                        onToggled: root.tuneYoutube = checked
                    }
                    PmCheckBox {
                        text: "Discord"
                        checked: root.tuneDiscord
                        enabled: !pm.zapretAutotune.running
                        onToggled: root.tuneDiscord = checked
                    }
                    PmCheckBox {
                        text: pm.isRu ? "Авто-применить лучшую" : "Auto-Apply Best"
                        checked: root.tuneAutoApply
                        enabled: !pm.zapretAutotune.running
                        onToggled: root.tuneAutoApply = checked
                    }

                    Row {
                        visible: root.currentFlavor() === "byedpi"
                        spacing: 4
                        Repeater {
                            model: [
                                { id: "byebyedpi", label: pm.isRu ? "ByeByeDPI (полный)" : "ByeByeDPI (full)" },
                                { id: "presets", label: pm.isRu ? "Быстрый (пресеты)" : "Fast (presets)" }
                            ]
                            delegate: Rectangle {
                                property bool active: root.tuneMode === modelData.id
                                height: 24; radius: 4
                                width: tmLbl.implicitWidth + 12
                                color: active ? "#153629" : "#222228"
                                border.color: active ? "#2ab878" : "#32323a"
                                Label {
                                    id: tmLbl; anchors.centerIn: parent
                                    text: modelData.label
                                    color: active ? "#ffffff" : "#a8a8b2"
                                    font.pixelSize: 10; font.bold: active
                                }
                                MouseArea {
                                    anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                    enabled: !pm.zapretAutotune.running
                                    onClicked: root.tuneMode = modelData.id
                                }
                            }
                        }
                    }

                    Item { Layout.fillWidth: true }

                    Rectangle {
                        height: 28; radius: 5
                        width: tuneBtnLbl.implicitWidth + 20
                        color: pm.zapretAutotune.running ? "#4a1b1b" : "#173b66"
                        border.color: pm.zapretAutotune.running ? "#ef5350" : "#4e97fa"
                        Label {
                            id: tuneBtnLbl; anchors.centerIn: parent
                            text: pm.zapretAutotune.running
                                ? (pm.isRu ? "Остановить тест" : "Stop Tune")
                                : (pm.isRu ? "Подобрать стратегию" : "Find Best Strategy")
                            color: "#ffffff"; font.pixelSize: 11; font.bold: true
                        }
                        MouseArea {
                            anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                            onClicked: {
                                if (pm.zapretAutotune.running) {
                                    pm.stopZapretAutotune()
                                } else {
                                    var m = root.currentFlavor() === "byedpi" ? root.tuneMode : "presets"
                                    pm.startZapretAutotune(root.currentFlavor(), root.tuneYoutube, root.tuneDiscord, root.tuneAutoApply, m)
                                }
                            }
                        }
                    }
                }

                // Live progress row
                RowLayout {
                    visible: !!pm.zapretAutotune.running
                    Layout.fillWidth: true
                    spacing: 10
                    ProgressBar {
                        Layout.fillWidth: true
                        from: 0
                        to: Math.max(1, pm.zapretAutotune.total || 1)
                        value: pm.zapretAutotune.currentIndex || 0
                    }
                    Label {
                        text: (pm.zapretAutotune.currentIndex || 0) + "/" + (pm.zapretAutotune.total || 0)
                              + (pm.zapretAutotune.currentProfile ? (" — " + pm.zapretAutotune.currentProfile) : "")
                        color: "#8ab8f8"; font.pixelSize: 11
                    }
                }

                // Ranked results list
                Item {
                    visible: (pm.zapretAutotune.results || []).length > 0
                    Layout.fillWidth: true
                    Layout.fillHeight: true

                    ListView {
                        id: tuneList
                        anchors.fill: parent
                        clip: true
                        spacing: 4
                        model: pm.zapretAutotune.results || []
                        ScrollBar.vertical: PmScrollBar {}
                        delegate: Rectangle {
                            width: tuneList.width - 10
                            height: 28; radius: 4
                            property bool isBest: modelData.profileId === pm.zapretAutotune.bestProfileId
                            color: isBest ? "#132920" : "#202026"
                            border.color: isBest ? "#1de966" : "#2d2d35"

                            RowLayout {
                                anchors.fill: parent
                                anchors.leftMargin: 10; anchors.rightMargin: 8
                                spacing: 10
                                Label {
                                    Layout.fillWidth: true
                                    text: (isBest ? "★ " : "") + (modelData.name || modelData.profileId || "")
                                    color: "#ffffff"; font.pixelSize: 11; font.bold: isBest
                                    elide: Text.ElideRight
                                }
                                Label {
                                    visible: (modelData.totalChecks || 0) > 0
                                    text: (modelData.passedChecks || 0) + "/" + (modelData.totalChecks || 0)
                                          + " (" + (modelData.successPercent || 0) + "%)"
                                          + (modelData.medianMs ? (" • " + modelData.medianMs + " ms") : "")
                                    color: (modelData.successPercent || 0) >= 80 ? "#1de966" : ((modelData.successPercent || 0) >= 40 ? "#fbbf24" : "#ef5350")
                                    font.pixelSize: 10; font.family: "monospace"
                                }
                                Label {
                                    visible: root.tuneYoutube
                                    text: "YT: " + (modelData.youtubeOk ? ((modelData.youtubeMs || 0) + " ms") : "FAIL")
                                    color: modelData.youtubeOk ? "#1de966" : "#ef5350"
                                    font.pixelSize: 11; font.family: "monospace"
                                }
                                Label {
                                    visible: root.tuneDiscord
                                    text: "DC: " + (modelData.discordOk ? ((modelData.discordMs || 0) + " ms") : "FAIL")
                                    color: modelData.discordOk ? "#1de966" : "#ef5350"
                                    font.pixelSize: 11; font.family: "monospace"
                                }
                                Rectangle {
                                    height: 20; radius: 3
                                    width: applyTuneLbl.implicitWidth + 12
                                    color: pm.zapretStatus.activeProfileId === modelData.profileId ? "#173b66" : "#2b2b34"
                                    border.color: "#4e97fa"
                                    Label {
                                        id: applyTuneLbl; anchors.centerIn: parent
                                        text: pm.zapretStatus.activeProfileId === modelData.profileId
                                            ? (pm.isRu ? "Активна" : "Active")
                                            : (pm.isRu ? "Выбрать" : "Apply")
                                        color: "#ffffff"; font.pixelSize: 10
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
                }
            }
        }

        // 4. Strategy Profiles + Per-App Overrides Split
        RowLayout {
            Layout.fillWidth: true
            Layout.fillHeight: true
            spacing: 12

            // LEFT: Strategy Profiles Card
            Rectangle {
                Layout.fillWidth: true
                Layout.fillHeight: true
                Layout.preferredWidth: 3
                radius: 6
                color: "#18181c"
                border.color: "#2a2a30"

                ColumnLayout {
                    anchors.fill: parent
                    anchors.margins: 12
                    spacing: 8

                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 8

                        Label {
                            text: pm.isRu ? "Стратегии Zapret" : "Zapret Strategies"
                            color: "#ffffff"; font.pixelSize: 13; font.bold: true
                        }

                        Row {
                            spacing: 4
                            Repeater {
                                model: [
                                    { id: "all", label: pm.isRu ? "Все" : "All" },
                                    { id: "byedpi", label: "ByeDPI" },
                                    { id: "zapret2", label: "Zapret v2" },
                                    { id: "flowseal", label: "Flowseal" }
                                ]
                                delegate: Rectangle {
                                    height: 22; radius: 4
                                    width: fLbl.implicitWidth + 12
                                    color: root.flavorFilter === modelData.id ? "#173b66" : "#222228"
                                    border.color: root.flavorFilter === modelData.id ? "#4e97fa" : "#32323a"
                                    Label {
                                        id: fLbl; anchors.centerIn: parent
                                        text: modelData.label
                                        color: root.flavorFilter === modelData.id ? "#ffffff" : "#a8a8b2"
                                        font.pixelSize: 10; font.bold: root.flavorFilter === modelData.id
                                    }
                                    MouseArea {
                                        anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                        onClicked: root.flavorFilter = modelData.id
                                    }
                                }
                            }
                        }

                        TextField {
                            Layout.fillWidth: true
                            implicitHeight: 26
                            placeholderText: pm.isRu ? "Поиск стратегии..." : "Search strategy..."
                            text: root.profileSearch
                            onTextChanged: root.profileSearch = text
                            color: "#e8e8ee"
                            placeholderTextColor: "#6e6e78"
                            font.pixelSize: 11
                            background: Rectangle { color: "#121216"; radius: 4; border.color: "#2c2c34" }
                        }

                        Rectangle {
                            height: 26; radius: 4
                            width: addProfLbl.implicitWidth + 14
                            color: "#1a3048"
                            border.color: "#4e97fa"
                            Label {
                                id: addProfLbl; anchors.centerIn: parent
                                text: pm.isRu ? "+ Своя стратегия" : "+ Custom"
                                color: "#ffffff"; font.pixelSize: 11; font.bold: true
                            }
                            MouseArea {
                                anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                onClicked: root.openNewProfileDrawer()
                            }
                        }
                    }

                    // Inline custom strategy editor drawer
                    Rectangle {
                        visible: root.showEditorDrawer
                        Layout.fillWidth: true
                        height: editorCol.implicitHeight + 16
                        radius: 5
                        color: "#121318"
                        border.color: "#385278"

                        ColumnLayout {
                            id: editorCol
                            anchors.fill: parent
                            anchors.margins: 8
                            spacing: 6

                            RowLayout {
                                Layout.fillWidth: true
                                spacing: 8
                                TextField {
                                    Layout.fillWidth: true; implicitHeight: 26
                                    placeholderText: pm.isRu ? "Название стратегии" : "Strategy name"
                                    text: root.editName
                                    onTextChanged: root.editName = text
                                    color: "#ffffff"; placeholderTextColor: "#6e6e78"; font.pixelSize: 11
                                    background: Rectangle { color: "#1c1c22"; radius: 4; border.color: "#34343e" }
                                }
                                Rectangle {
                                    height: 26; radius: 4
                                    width: edFlLbl.implicitWidth + 14
                                    color: "#222632"; border.color: "#4e97fa"
                                    Label { id: edFlLbl; anchors.centerIn: parent; text: root.editFlavor; color: "#ffffff"; font.pixelSize: 11 }
                                    MouseArea {
                                        anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                        onClicked: root.editFlavor = (root.editFlavor === "byedpi" ? "zapret2" : (root.editFlavor === "zapret2" ? "flowseal" : "byedpi"))
                                    }
                                }
                            }

                            RowLayout {
                                Layout.fillWidth: true
                                spacing: 8
                                TextField {
                                    Layout.fillWidth: true; implicitHeight: 26
                                    placeholderText: "TCP ports (e.g. 80,443)"
                                    text: root.editTcpPorts
                                    onTextChanged: root.editTcpPorts = text
                                    color: "#e8e8ee"; placeholderTextColor: "#6e6e78"; font.pixelSize: 11
                                    background: Rectangle { color: "#1c1c22"; radius: 4; border.color: "#34343e" }
                                }
                                TextField {
                                    Layout.fillWidth: true; implicitHeight: 26
                                    placeholderText: "UDP ports (e.g. 443,50000-50100)"
                                    text: root.editUdpPorts
                                    onTextChanged: root.editUdpPorts = text
                                    color: "#e8e8ee"; placeholderTextColor: "#6e6e78"; font.pixelSize: 11
                                    background: Rectangle { color: "#1c1c22"; radius: 4; border.color: "#34343e" }
                                }
                            }

                            TextField {
                                Layout.fillWidth: true; implicitHeight: 28
                                placeholderText: pm.isRu ? "Аргументы ciadpi / nfqws2 / winws2 (через пробел)" : "ciadpi / nfqws2 / winws2 arguments"
                                text: root.editArgs
                                onTextChanged: root.editArgs = text
                                color: "#e8e8ee"; placeholderTextColor: "#6e6e78"; font.pixelSize: 11; font.family: "monospace"
                                background: Rectangle { color: "#1c1c22"; radius: 4; border.color: "#34343e" }
                            }

                            RowLayout {
                                Layout.fillWidth: true
                                spacing: 8
                                TextField {
                                    Layout.fillWidth: true; implicitHeight: 26
                                    placeholderText: pm.isRu ? "Описание" : "Description"
                                    text: root.editDesc
                                    onTextChanged: root.editDesc = text
                                    color: "#e8e8ee"; placeholderTextColor: "#6e6e78"; font.pixelSize: 11
                                    background: Rectangle { color: "#1c1c22"; radius: 4; border.color: "#34343e" }
                                }
                                Rectangle {
                                    height: 26; radius: 4; width: saveEdLbl.implicitWidth + 16
                                    color: "#153d26"; border.color: "#1de966"
                                    Label { id: saveEdLbl; anchors.centerIn: parent; text: pm.isRu ? "Сохранить" : "Save"; color: "#ffffff"; font.pixelSize: 11; font.bold: true }
                                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.saveEditorProfile() }
                                }
                                Rectangle {
                                    height: 26; radius: 4; width: cancelEdLbl.implicitWidth + 14
                                    color: "#26262e"; border.color: "#3c3c44"
                                    Label { id: cancelEdLbl; anchors.centerIn: parent; text: pm.isRu ? "Отмена" : "Cancel"; color: "#cacaca"; font.pixelSize: 11 }
                                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.showEditorDrawer = false }
                                }
                            }
                        }
                    }

                    Item {
                        Layout.fillWidth: true
                        Layout.fillHeight: true

                        ListView {
                            id: profilesList
                            anchors.fill: parent
                            clip: true
                            spacing: 6
                            model: root.filteredProfiles()
                            ScrollBar.vertical: PmScrollBar {}

                            delegate: Rectangle {
                                width: profilesList.width - 10
                                height: 64
                                radius: 5
                                property bool isActive: pm.zapretStatus.activeProfileId === modelData.id
                                color: isActive ? "#132338" : "#202026"
                                border.color: isActive ? "#4e97fa" : "#2e2e36"

                                RowLayout {
                                    anchors.fill: parent
                                    anchors.leftMargin: 12; anchors.rightMargin: 10
                                    spacing: 10

                                    ColumnLayout {
                                        Layout.fillWidth: true
                                        spacing: 3
                                        Row {
                                            spacing: 6
                                            Label {
                                                text: modelData.name || modelData.id || ""
                                                color: "#ffffff"; font.pixelSize: 12; font.bold: true
                                            }
                                            Rectangle {
                                                anchors.verticalCenter: parent.verticalCenter
                                                height: 16; radius: 3
                                                width: tagLbl.implicitWidth + 10
                                                color: modelData.flavor === "byedpi" ? "#153629" : (modelData.flavor === "flowseal" ? "#2e233b" : "#1c2d3f")
                                                border.color: modelData.flavor === "byedpi" ? "#2ab878" : (modelData.flavor === "flowseal" ? "#8b63c7" : "#3a5a80")
                                                Label {
                                                    id: tagLbl; anchors.centerIn: parent
                                                    text: modelData.flavor === "byedpi" ? "ByeDPI" : (modelData.flavor === "flowseal" ? "Flowseal" : "Zapret2")
                                                    color: "#d8d8e6"; font.pixelSize: 9; font.bold: true
                                                }
                                            }
                                            Rectangle {
                                                visible: !modelData.builtin && !modelData.sourceFile
                                                anchors.verticalCenter: parent.verticalCenter
                                                height: 16; radius: 3
                                                width: custTagLbl.implicitWidth + 8
                                                color: "#2a2b1d"; border.color: "#a89838"
                                                Label { id: custTagLbl; anchors.centerIn: parent; text: pm.isRu ? "Своя" : "Custom"; color: "#f2db6b"; font.pixelSize: 9 }
                                            }
                                        }
                                        Label {
                                            Layout.fillWidth: true
                                            text: (modelData.description || modelData.sourceFile || ((modelData.args || []).join(" ")))
                                            color: "#8e8e98"; font.pixelSize: 10
                                            elide: Text.ElideRight
                                        }
                                    }

                                    Rectangle {
                                        height: 24; radius: 4
                                        width: edBtnLbl.implicitWidth + 12
                                        color: "#26262e"; border.color: "#383842"
                                        Label { id: edBtnLbl; anchors.centerIn: parent; text: pm.isRu ? "Парам." : "Edit"; color: "#cacaca"; font.pixelSize: 10 }
                                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.openEditProfileDrawer(modelData) }
                                    }

                                    Rectangle {
                                        visible: !modelData.builtin && !modelData.sourceFile
                                        height: 24; radius: 4
                                        width: delBtnLbl.implicitWidth + 10
                                        color: "#3a1d1d"; border.color: "#ef5350"
                                        Label { id: delBtnLbl; anchors.centerIn: parent; text: "×"; color: "#ff9a9a"; font.pixelSize: 12; font.bold: true }
                                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: pm.deleteZapretProfile(modelData.id) }
                                    }

                                    Rectangle {
                                        height: 24; radius: 4
                                        width: useBtnLbl.implicitWidth + 14
                                        color: isActive ? "#153d26" : "#173b66"
                                        border.color: isActive ? "#1de966" : "#4e97fa"
                                        Label {
                                            id: useBtnLbl; anchors.centerIn: parent
                                            text: isActive ? (pm.isRu ? "Активна" : "Active") : (pm.isRu ? "Применить" : "Apply")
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
                        PmWheelHelper { anchors.fill: profilesList; flickable: profilesList }
                    }
                }
            }

            // RIGHT: Per-App Overrides Panel
            Rectangle {
                Layout.fillWidth: true
                Layout.fillHeight: true
                Layout.preferredWidth: 2
                radius: 6
                color: "#18181c"
                border.color: "#2a2a30"

                ColumnLayout {
                    anchors.fill: parent
                    anchors.margins: 12
                    spacing: 8

                    Label {
                        text: pm.isRu ? "Отдельные правила для приложений" : "Per-App Zapret Overrides"
                        color: "#ffffff"; font.pixelSize: 13; font.bold: true
                    }
                    Label {
                        Layout.fillWidth: true
                        wrapMode: Text.WordWrap
                        text: pm.isRu
                            ? "Настройте персональную стратегию, включение или аргументы в карточке каждого приложения (Раздел «Приложения»)."
                            : "Assign independent strategies, disable bypass, or pass custom arguments per application in Apps -> App Details."
                        color: "#80808a"
                        font.pixelSize: 11
                    }

                    Rectangle {
                        Layout.fillWidth: true
                        visible: (pm.zapretStatus.perAppIsolation || "") === "global-only"
                        radius: 6
                        color: "#1ff59e0b"
                        border.color: "#44f59e0b"
                        border.width: 1
                        implicitHeight: winWarnLabel.implicitHeight + 14

                        Label {
                            id: winWarnLabel
                            anchors.fill: parent
                            anchors.margins: 7
                            wrapMode: Text.WordWrap
                            color: "#fbbf24"
                            font.pixelSize: 11
                            text: pm.isRu
                                ? "Установленный winws2 не поддерживает фильтрацию по процессам (--applist) — сейчас работает одна глобальная стратегия. Обновите Zapret v2 до v1.0.9+ для раздельных стратегий по приложениям на Windows."
                                : "Installed winws2 does not support process filtering (--applist) — running one global strategy. Update Zapret v2 to v1.0.9+ to enable per-app strategies on Windows."
                        }
                    }

                    Item {
                        Layout.fillWidth: true
                        Layout.fillHeight: true

                        ListView {
                            id: appOvrList
                            anchors.fill: parent
                            clip: true
                            spacing: 6
                            model: root.overriddenApps()
                            ScrollBar.vertical: PmScrollBar {}

                            delegate: Rectangle {
                                width: appOvrList.width - 10
                                height: 52
                                radius: 5
                                color: "#202026"
                                border.color: "#2e2e36"

                                RowLayout {
                                    anchors.fill: parent
                                    anchors.leftMargin: 10; anchors.rightMargin: 10
                                    spacing: 8

                                    Item {
                                        Layout.fillWidth: true
                                        Layout.fillHeight: true
                                        ColumnLayout {
                                            anchors.verticalCenter: parent.verticalCenter
                                            width: parent.width
                                            spacing: 2
                                            Label {
                                                Layout.fillWidth: true
                                                text: modelData.name || modelData.id || ""
                                                color: "#ffffff"; font.pixelSize: 12; font.bold: true
                                                elide: Text.ElideRight
                                            }
                                            Label {
                                                Layout.fillWidth: true
                                                property string zMode: modelData.zapretMode || "default"
                                                property string zProf: modelData.zapretProfileName || modelData.zapretProfileId || ""
                                                property string zArgs: modelData.zapretCustomArgs || ""
                                                text: (zMode === "disabled" ? (pm.isRu ? "Отключён" : "Disabled")
                                                       : (zMode === "enabled" ? (pm.isRu ? "Вкл" : "Enabled") : (pm.isRu ? "Авто" : "Auto")))
                                                      + (zProf !== "" ? (" • " + zProf) : "")
                                                      + (zArgs !== "" ? (" • " + zArgs) : "")
                                                color: zMode === "disabled" ? "#ef5350" : "#8ab8f8"
                                                font.pixelSize: 10
                                                elide: Text.ElideRight
                                            }
                                        }
                                        MouseArea {
                                            anchors.fill: parent
                                            cursorShape: Qt.PointingHandCursor
                                            onClicked: root.openApp(modelData.key)
                                        }
                                    }

                                    Rectangle {
                                        height: 22; radius: 4
                                        width: clrLbl.implicitWidth + 10
                                        color: "#282830"; border.color: "#3a3a44"
                                        Label { id: clrLbl; anchors.centerIn: parent; text: pm.isRu ? "Сброс" : "Reset"; color: "#cacaca"; font.pixelSize: 10 }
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
                            width: parent.width - 24
                            horizontalAlignment: Text.AlignHCenter
                            wrapMode: Text.WordWrap
                            text: pm.isRu
                                ? "Пока нет переопределений.\nВсе приложения используют глобальную стратегию Zapret."
                                : "No per-app overrides yet.\nAll apps follow the global Zapret strategy."
                            color: "#6b6b76"; font.pixelSize: 11
                        }
                    }
                }
            }
        }
    }

    // Windows-only conflict warning: WinDivert (Zapret) cannot run while the
    // Portmaster firewall/kext is active, so starting Zapret stops that filter.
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
            radius: 8
            color: "#18191e"
            border.color: "#ef5350"
            MouseArea { anchors.fill: parent; onClicked: function(m) { m.accepted = true } }

            ColumnLayout {
                id: fwWarningCol
                anchors.fill: parent; anchors.margins: 18; spacing: 12
                Label {
                    Layout.fillWidth: true
                    text: pm.isRu ? "Отключение фильтра Portmaster" : "Stop Portmaster Firewall"
                    color: "#ffffff"; font.pixelSize: 15; font.bold: true
                }
                Label {
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    text: pm.isRu
                        ? "Zapret использует WinDivert, который конфликтует с фильтром Portmaster (kext). При запуске Zapret фильтр Portmaster будет остановлен: защита и правила Portmaster перестанут работать, пока Zapret запущен. После остановки Zapret фильтр Portmaster будет запущен автоматически.\n\nЧтобы сохранить защиту Portmaster, выберите движок «ByeDPI (Userspace)»."
                        : "Zapret uses WinDivert, which conflicts with the Portmaster firewall (kext). Starting Zapret will stop the Portmaster firewall: Portmaster protection and rules will be inactive while Zapret runs. The Portmaster firewall will be restarted automatically when Zapret stops.\n\nTo keep Portmaster protection active, switch to the \"ByeDPI (Userspace)\" engine."
                    color: "#b8b8c2"; font.pixelSize: 12
                }
                RowLayout {
                    Layout.fillWidth: true; spacing: 8
                    Item { Layout.fillWidth: true }
                    Rectangle {
                        height: 30; radius: 4; color: "#25262e"; implicitWidth: fwCancelLbl.implicitWidth + 18
                        Label { id: fwCancelLbl; anchors.centerIn: parent; text: pm.isRu ? "Отмена" : "Cancel"; color: "#cacaca"; font.pixelSize: 11 }
                        MouseArea {
                            anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                            onClicked: root.showFirewallWarning = false
                        }
                    }
                    Rectangle {
                        height: 30; radius: 4; color: "#a13a3a"; implicitWidth: fwConfirmLbl.implicitWidth + 20
                        Label { id: fwConfirmLbl; anchors.centerIn: parent; text: pm.isRu ? "Запустить всё равно" : "Start Anyway"; color: "#ffffff"; font.pixelSize: 11; font.bold: true }
                        MouseArea {
                            anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                            onClicked: {
                                root.showFirewallWarning = false
                                pm.startZapret()
                            }
                        }
                    }
                }
            }
        }
    }
}
