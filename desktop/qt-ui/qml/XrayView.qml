import QtQuick
import QtQuick.Controls
import QtQuick.Controls.Basic as B
import QtQuick.Layouts

Item {
    id: root
    signal openGlobalRuleBuilder()

    property bool showSubDrawer: false
    property bool showLinkDrawer: false
    property bool showGeoDrawer: false
    property string geoSourceDraft: pm.xrayGeodataSource || "loyalsoldier"
    property string nodeSearch: ""
    property string selectedCountry: "" // Clicking a country on map or sidebar opens its nodes + flag panel!
    property var cachedWorld: []
    property string lastWorldSig: ""

    component PmMenu: B.Menu {
        background: Rectangle {
            implicitWidth: 210
            color: "#1b1b1e"
            border.color: "#2e2e36"
            radius: 6
        }
        delegate: B.MenuItem {
            id: mi
            implicitWidth: 210
            implicitHeight: 34
            contentItem: Label {
                text: mi.text
                font.pixelSize: 12
                color: mi.enabled ? (mi.highlighted ? "#ffffff" : "#d4d4dc") : "#5e5e66"
                verticalAlignment: Text.AlignVCenter
                leftPadding: 10
            }
            background: Rectangle {
                radius: 4
                color: mi.highlighted && mi.enabled ? "#2a2d38" : "transparent"
            }
        }
    }

    Connections {
        target: pm
        function onSettingsChanged() {
            root.geoSourceDraft = pm.xrayGeodataSource || "loyalsoldier"
        }
    }

    function activeWin() { return !Window.window || Window.window.visible }

    function syncXrayMap(force) {
        if (!root.visible || !activeWin()) return
        var pins = pm.mapPins || []
        var st = pm.xrayStatus || ({})
        var sig = (st.connected ? "1:" : "0:") + (st.nodeId || "") + "|"
        for (var i = 0; i < pins.length; i++) {
            sig += (pins[i].country || "") + (pins[i].active ? "*," : ",")
        }
        if (!force && sig === root.lastWorldSig) return
        root.lastWorldSig = sig
        worldCanvas.requestPaint()
        if (mapBox.hoveredHitKey !== "" || root.selectedCountry !== "") hoverCanvas.requestPaint()
    }

    function filteredNodes(countryOverride) {
        var src = pm.xrayNodes || []
        var q = nodeSearch.toLowerCase().trim()
        var targetCC = countryOverride !== undefined ? countryOverride : selectedCountry
        var cc = (targetCC || "").trim().toUpperCase()
        var out = []
        for (var i = 0; i < src.length; i++) {
            var n = src[i]
            if (cc !== "" && (n.country || "").trim().toUpperCase() !== cc) continue
            if (q !== "") {
                var hay = ((n.name || "") + " " + (n.country || "") + " " + (n.address || "") + " " + (n.protocol || "")).toLowerCase()
                if (hay.indexOf(q) < 0) continue
            }
            out.push(n)
        }
        return out
    }

    function availableCountries() {
        var src = pm.xrayNodes || []
        var seen = {}
        var out = []
        for (var i = 0; i < src.length; i++) {
            var cc = (src[i].country || "").trim().toUpperCase()
            if (cc !== "" && !seen[cc]) {
                seen[cc] = true
                out.push(cc)
            }
        }
        out.sort()
        return out
    }

    Connections {
        target: pm
        function onWorldMapReady() {
            root.cachedWorld = pm.worldCountries || []
            root.syncXrayMap(true)
            if (root.visible && root.activeWin()) hoverCanvas.requestPaint()
        }
        function onXrayChanged() { root.syncXrayMap(false) }
    }
    onVisibleChanged: if (visible) { root.syncXrayMap(true); hoverCanvas.requestPaint() }
    onSelectedCountryChanged: if (root.visible && root.activeWin()) hoverCanvas.requestPaint()

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: 18
        spacing: 12

        // 1. Top Toolbar Matching Angular xray-page.html (Buttons above map so map keeps full space!)
        Rectangle {
            Layout.fillWidth: true
            height: 54
            radius: 6
            color: "#191a1e"
            border.color: "#282a32"

            RowLayout {
                anchors.fill: parent
                anchors.leftMargin: 12; anchors.rightMargin: 12
                spacing: 7

                Label {
                    text: pm.t("xray.title", pm.lang)
                    color: "#ffffff"; font.pixelSize: 15; font.bold: true
                }

                Rectangle {
                    height: 20; radius: 4
                    color: (pm.xrayStatus.geoipAvailable && pm.xrayStatus.geositeAvailable) ? "#13293e" : "#3a2c12"
                    implicitWidth: geoBadge.implicitWidth + 10
                    Label {
                        id: geoBadge; anchors.centerIn: parent
                        text: (pm.xrayStatus.geoipAvailable && pm.xrayStatus.geositeAvailable)
                              ? "GeoIP + GeoSite" : (pm.isRu ? "Нет баз Geo" : "Geo Missing")
                        color: (pm.xrayStatus.geoipAvailable && pm.xrayStatus.geositeAvailable) ? "#89b7ff" : "#e9d81d"
                        font.pixelSize: 9; font.bold: true
                    }
                }

                RowLayout {
                    spacing: 5
                    PmSwitch { checked: pm.globalVpn; onToggled: pm.toggleGlobalVpn() }
                    Label { text: pm.isRu ? "Весь трафик" : "Route All"; color: "#cacad4"; font.pixelSize: 11 }
                }

                RowLayout {
                    spacing: 5
                    PmSwitch { checked: pm.autoConnectXray; onToggled: pm.updateSetting("xray/autoConnect", checked) }
                    Label { text: pm.isRu ? "Автоподкл." : "Auto"; color: "#cacad4"; font.pixelSize: 11 }
                }

                RowLayout {
                    spacing: 5
                    PmSwitch { checked: pm.xrayAutoUpdate; onToggled: pm.updateSetting("xray/autoUpdate", checked) }
                    Label {
                        text: pm.isRu ? "Автообновл." : "Auto-upd"
                        color: "#cacad4"; font.pixelSize: 11
                        ToolTip.visible: autoUpdMa.containsMouse
                        ToolTip.text: pm.isRu
                                       ? "Автообновление xray-rust и гео-баз с сверкой SHA-256 (раз в 6 ч)"
                                       : "Auto-update xray-rust and geo databases with SHA-256 verification (every 6h)"
                        ToolTip.delay: 300
                        MouseArea { id: autoUpdMa; anchors.fill: parent; hoverEnabled: true }
                    }
                }

                Item { Layout.fillWidth: true }

                Rectangle {
                    height: 28; radius: 4; color: "#1c283a"; border.color: "#4e97fa"
                    implicitWidth: gRbLbl.implicitWidth + 10
                    Label { id: gRbLbl; anchors.centerIn: parent; text: pm.isRu ? "⚙ Правила" : "⚙ Xray Rules"; color: "#89b7ff"; font.pixelSize: 10; font.bold: true }
                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.openGlobalRuleBuilder() }
                }

                Rectangle {
                    height: 28; radius: 4; color: "#153629"; border.color: "#2ab878"
                    implicitWidth: rtPreLbl.implicitWidth + 12
                    Label { id: rtPreLbl; anchors.centerIn: parent; text: pm.isRu ? "⚡ Пресеты маршрута ▾" : "⚡ Routing Presets ▾"; color: "#ffffff"; font.pixelSize: 10; font.bold: true }
                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: routingPresetsMenu.open() }
                    PmMenu {
                        id: routingPresetsMenu
                        y: parent.height + 4
                        MenuItem { text: pm.isRu ? "РФ напрямую, остальное через VPN" : "RU Direct, Rest via VPN"; onTriggered: pm.applyRoutingPreset("ru_direct") }
                        MenuItem { text: pm.isRu ? "Только заблокированные + ИИ через VPN" : "Blocked + AI Only via VPN"; onTriggered: pm.applyRoutingPreset("blocked_only") }
                        MenuItem { text: pm.isRu ? "Игры + РФ напрямую, YouTube/Discord/ИИ → VPN" : "Games + RU Direct, YT/DC/AI → VPN"; onTriggered: pm.applyRoutingPreset("gaming_split") }
                        MenuItem { text: pm.isRu ? "Всё через VPN (кроме локальной сети)" : "All via VPN (except LAN)"; onTriggered: pm.applyRoutingPreset("all_vpn") }
                    }
                }

                Rectangle {
                    height: 28; radius: 4; color: "#22242a"; border.color: "#363842"
                    implicitWidth: rstLbl.implicitWidth + 10
                    Label { id: rstLbl; anchors.centerIn: parent; text: pm.t("apps.resetDirect", pm.lang); color: "#cacaca"; font.pixelSize: 10 }
                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: pm.resetAllAppOverrides() }
                }

                Rectangle {
                    id: geoBtn
                    readonly property var geoUpd: pm.xrayUpdates || ({})
                    readonly property bool geoUpdate: !!(geoBtn.geoUpd.geodata &&
                        (((geoBtn.geoUpd.geodata.geoip || {}).updateAvailable) || ((geoBtn.geoUpd.geodata.geosite || {}).updateAvailable)))
                    implicitHeight: 28; Layout.preferredHeight: 28; radius: 4
                    color: root.showGeoDrawer ? "#294670" : (geoBtn.geoUpdate ? "#153020" : "#22242a")
                    border.color: root.showGeoDrawer ? "#4e97fa" : (geoBtn.geoUpdate ? "#1de966" : "#363842")
                    implicitWidth: geoLbl.implicitWidth + 10
                    Label {
                        id: geoLbl; anchors.centerIn: parent
                        text: (geoBtn.geoUpdate ? "↑ " : "") + (pm.isRu ? "Базы Geo" : "Geodata")
                        color: geoBtn.geoUpdate ? "#1de966" : "#ffffff"; font.pixelSize: 10; font.bold: geoBtn.geoUpdate || root.showGeoDrawer
                    }
                    ToolTip.visible: geoMa.containsMouse
                    ToolTip.text: geoBtn.geoUpdate
                                  ? (pm.isRu ? "Доступно обновление гео-баз — выбрать источник / скачать" : "Geodata update available — choose source / install")
                                  : (pm.isRu ? "Выбрать источник geoip.dat/geosite.dat или указать свою ссылку" : "Select geoip.dat/geosite.dat source or enter custom URLs")
                    ToolTip.delay: 300
                    MouseArea {
                        id: geoMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                        onClicked: {
                            root.showGeoDrawer = !root.showGeoDrawer
                            if (root.showGeoDrawer) {
                                root.showSubDrawer = false
                                root.showLinkDrawer = false
                                root.geoSourceDraft = pm.xrayGeodataSource || "loyalsoldier"
                            }
                        }
                    }
                }

                Rectangle {
                    id: binBtn
                    readonly property var binUpd: pm.xrayUpdates || ({})
                    readonly property bool binUpdate: !!(binBtn.binUpd.binary && binBtn.binUpd.binary.updateAvailable)
                    implicitHeight: 28; Layout.preferredHeight: 28; radius: 4
                    color: binBtn.binUpdate ? "#153020" : "#22242a"
                    border.color: binBtn.binUpdate ? "#1de966" : "#363842"
                    implicitWidth: binLbl.implicitWidth + 10
                    Label {
                        id: binLbl; anchors.centerIn: parent
                        text: (binBtn.binUpdate ? "↑ " : "") + "xray-rust"
                        color: binBtn.binUpdate ? "#1de966" : "#cacaca"; font.pixelSize: 10; font.bold: binBtn.binUpdate
                    }
                    ToolTip.visible: binMa.containsMouse
                    ToolTip.text: binBtn.binUpdate
                                  ? (pm.isRu ? "Доступно обновление xray-rust — нажмите для установки" : "xray-rust update available — click to install")
                                  : (pm.isRu ? "Скачать/обновить бинарник xray-rust" : "Download/update the xray-rust binary")
                    ToolTip.delay: 300
                    MouseArea { id: binMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: pm.downloadXrayBinary() }
                }

                Rectangle {
                    height: 28; radius: 4; color: root.showSubDrawer ? "#4e97fa" : "#22242a"; border.color: "#363842"
                    implicitWidth: subBtnLbl.implicitWidth + 10
                    Label { id: subBtnLbl; anchors.centerIn: parent; text: "+ " + pm.t("xray.addSub", pm.lang); color: "#ffffff"; font.pixelSize: 10 }
                    MouseArea {
                        anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                        onClicked: { root.showSubDrawer = !root.showSubDrawer; if (root.showSubDrawer) { root.showLinkDrawer = false; root.showGeoDrawer = false } }
                    }
                }

                Rectangle {
                    height: 28; radius: 4; color: root.showLinkDrawer ? "#4e97fa" : "#22242a"; border.color: "#363842"
                    implicitWidth: lnkBtnLbl.implicitWidth + 10
                    Label { id: lnkBtnLbl; anchors.centerIn: parent; text: "+ " + pm.t("xray.addManual", pm.lang); color: "#ffffff"; font.pixelSize: 10 }
                    MouseArea {
                        anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                        onClicked: { root.showLinkDrawer = !root.showLinkDrawer; if (root.showLinkDrawer) { root.showSubDrawer = false; root.showGeoDrawer = false } }
                    }
                }
            }
        }

        // Inline Drawers (+ Subscription / + Link)
        Rectangle {
            visible: root.showSubDrawer
            Layout.fillWidth: true
            implicitHeight: subDrawerCol.implicitHeight + 20
            radius: 6; color: "#1d1e24"; border.color: "#4e97fa"
            property string hwidMode: "auto" // "auto" | "random" | "custom"
            function genHexHwid() {
                var chars = "0123456789abcdef"
                var s = ""
                for (var i = 0; i < 32; i++) s += chars[Math.floor(Math.random() * 16)]
                return s
            }
            ColumnLayout {
                id: subDrawerCol
                anchors.fill: parent; anchors.margins: 10; spacing: 8
                RowLayout {
                    Layout.fillWidth: true; spacing: 10
                    TextField {
                        id: subUrlField
                        Layout.fillWidth: true
                        placeholderText: "https://example.com/subscription"
                        placeholderTextColor: "#66666e"; color: "#ffffff"; font.pixelSize: 12
                        background: Rectangle { color: "#121213"; radius: 4; border.color: "#2e2e32" }
                    }
                    Rectangle {
                        height: 28; radius: 4; color: "#4e97fa"
                        implicitWidth: saveSubLbl.implicitWidth + 18
                        Label { id: saveSubLbl; anchors.centerIn: parent; text: pm.isRu ? "Добавить" : "Import"; color: "#ffffff"; font.pixelSize: 11; font.bold: true }
                        MouseArea {
                            anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                            onClicked: {
                                if (subUrlField.text.trim() !== "") {
                                    var box = subDrawerCol.parent
                                    var isRand = (box.hwidMode === "random")
                                    var hwidVal = (box.hwidMode === "custom") ? subHwidField.text.trim() : ""
                                    pm.addSubscription(subUrlField.text.trim(), hwidVal, isRand)
                                    subUrlField.text = ""; subHwidField.text = ""; root.showSubDrawer = false
                                }
                            }
                        }
                    }
                }
                RowLayout {
                    Layout.fillWidth: true; spacing: 6
                    Label { text: "HWID:"; color: "#9e9ea6"; font.pixelSize: 10; font.bold: true }
                    Repeater {
                        model: [
                            { id: "auto",   ru: "Авто",       en: "Auto" },
                            { id: "random", ru: "Случайный",  en: "Random" },
                            { id: "custom", ru: "Свой HWID",  en: "Custom" }
                        ]
                        delegate: Rectangle {
                            height: 24; radius: 4
                            property var box: subDrawerCol.parent
                            color: box.hwidMode === modelData.id ? "#1c3354" : "#15161b"
                            border.color: box.hwidMode === modelData.id ? "#4e97fa" : "#2e2e38"
                            implicitWidth: hmLbl.implicitWidth + 12
                            Label { id: hmLbl; anchors.centerIn: parent; text: pm.isRu ? modelData.ru : modelData.en; color: "#ffffff"; font.pixelSize: 10 }
                            MouseArea {
                                anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                onClicked: {
                                    box.hwidMode = modelData.id
                                    if (modelData.id === "custom" && subHwidField.text.trim() === "") {
                                        subHwidField.text = box.genHexHwid()
                                    }
                                }
                            }
                        }
                    }
                    TextField {
                        id: subHwidField
                        visible: subDrawerCol.parent.hwidMode === "custom"
                        Layout.fillWidth: true
                        height: 26
                        placeholderText: pm.isRu ? "Введите свой x-hwid или сгенерируйте..." : "Enter custom x-hwid or generate..."
                        placeholderTextColor: "#66666e"; color: "#89b7ff"; font.pixelSize: 11; font.family: "monospace"
                        background: Rectangle { color: "#121213"; radius: 4; border.color: "#2e2e32" }
                    }
                    Rectangle {
                        visible: subDrawerCol.parent.hwidMode === "custom"
                        height: 26; radius: 4; color: "#222430"; border.color: "#383c50"
                        implicitWidth: rollLbl.implicitWidth + 12
                        Label { id: rollLbl; anchors.centerIn: parent; text: pm.isRu ? "🎲 Сгенерировать" : "🎲 Roll"; color: "#dcdce4"; font.pixelSize: 10 }
                        MouseArea {
                            anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                            onClicked: subHwidField.text = subDrawerCol.parent.genHexHwid()
                        }
                    }
                    Item { visible: subDrawerCol.parent.hwidMode !== "custom"; Layout.fillWidth: true }
                }
            }
        }

        Rectangle {
            visible: root.showLinkDrawer
            Layout.fillWidth: true
            height: 50; radius: 6; color: "#1d1e24"; border.color: "#4e97fa"
            RowLayout {
                anchors.fill: parent; anchors.margins: 10; spacing: 10
                TextField {
                    id: linkField
                    Layout.fillWidth: true
                    placeholderText: "vless://... trojan://... ss://... wg://... awg://... amneziawg://... (.conf)"
                    placeholderTextColor: "#66666e"; color: "#ffffff"; font.pixelSize: 12; font.family: "monospace"
                    background: Rectangle { color: "#121213"; radius: 4; border.color: "#2e2e32" }
                }
                Rectangle {
                    height: 28; radius: 4; color: "#4e97fa"
                    implicitWidth: saveLnkLbl.implicitWidth + 18
                    Label { id: saveLnkLbl; anchors.centerIn: parent; text: pm.isRu ? "Добавить" : "Add Node"; color: "#ffffff"; font.pixelSize: 11; font.bold: true }
                    MouseArea {
                        anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                        onClicked: {
                            if (linkField.text.trim() !== "") {
                                pm.addManualLink(linkField.text.trim())
                                linkField.text = ""; root.showLinkDrawer = false
                            }
                        }
                    }
                }
            }
        }

        Rectangle {
            visible: root.showGeoDrawer
            Layout.fillWidth: true
            implicitHeight: geoDrawCol.implicitHeight + 20
            radius: 6; color: "#1d1e24"; border.color: "#4e97fa"
            ColumnLayout {
                id: geoDrawCol
                anchors.left: parent.left; anchors.right: parent.right; anchors.top: parent.top
                anchors.margins: 10; spacing: 8

                RowLayout {
                    Layout.fillWidth: true
                    spacing: 6
                    Label {
                        text: pm.isRu ? "Источник баз (geoip.dat / geosite.dat):" : "Geodata source (geoip.dat / geosite.dat):"
                        color: "#cacad4"; font.pixelSize: 11; font.bold: true
                    }
                    Repeater {
                        model: [
                            { id: "loyalsoldier", label: pm.isRu ? "Loyalsoldier (по умолч.)" : "Loyalsoldier (Default)" },
                            { id: "runetfreedom", label: "RunetFreedom (RU)" },
                            { id: "v2fly",        label: "V2Fly" },
                            { id: "metacubex",    label: "MetaCubeX" },
                            { id: "custom",       label: pm.isRu ? "Свои ссылки" : "Custom URLs" }
                        ]
                        delegate: Rectangle {
                            height: 24; radius: 4
                            color: root.geoSourceDraft === modelData.id ? "#1f3c66" : "#15161b"
                            border.color: root.geoSourceDraft === modelData.id ? "#4e97fa" : "#2f313b"
                            implicitWidth: gsLbl.implicitWidth + 12
                            Label { id: gsLbl; anchors.centerIn: parent; text: modelData.label; color: root.geoSourceDraft === modelData.id ? "#ffffff" : "#9e9ea8"; font.pixelSize: 10; font.bold: root.geoSourceDraft === modelData.id }
                            MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.geoSourceDraft = modelData.id }
                        }
                    }
                    Item { Layout.fillWidth: true }
                    Rectangle {
                        height: 26; radius: 4; color: "#1a6b3c"; border.color: "#1de966"
                        implicitWidth: dlGeoNowLbl.implicitWidth + 16
                        Label { id: dlGeoNowLbl; anchors.centerIn: parent; text: pm.isRu ? "Скачать / Обновить" : "Download / Update"; color: "#ffffff"; font.pixelSize: 11; font.bold: true }
                        MouseArea {
                            anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                            onClicked: {
                                pm.downloadGeodataWithSource(root.geoSourceDraft, geoipUrlField.text, geositeUrlField.text)
                                root.showGeoDrawer = false
                            }
                        }
                    }
                }

                RowLayout {
                    Layout.fillWidth: true
                    visible: root.geoSourceDraft === "custom"
                    spacing: 8
                    TextField {
                        id: geoipUrlField
                        Layout.fillWidth: true
                        text: pm.xrayGeoipUrl
                        placeholderText: "https://.../geoip.dat"
                        placeholderTextColor: "#66666e"; color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                        background: Rectangle { color: "#121213"; radius: 4; border.color: "#2e2e32" }
                    }
                    TextField {
                        id: geositeUrlField
                        Layout.fillWidth: true
                        text: pm.xrayGeositeUrl
                        placeholderText: "https://.../geosite.dat"
                        placeholderTextColor: "#66666e"; color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                        background: Rectangle { color: "#121213"; radius: 4; border.color: "#2e2e32" }
                    }
                }
            }
        }

        // 2. Full-Height Split Layout: Interactive Map Left + Node/Sub Panel Right (1:1 Angular xray-page.html)
        RowLayout {
            Layout.fillWidth: true
            Layout.fillHeight: true
            spacing: 14

            // LEFT/CENTER: World Map Canvas + Floating Overlays + Bottom Country Nodes Strip
            Rectangle {
                id: mapBox
                Layout.fillWidth: true
                Layout.fillHeight: true
                radius: 6
                color: "#111112"
                border.color: "#25262e"
                clip: true

                property real zoomScale: 1.0
                property real panX: 0.0
                property real panY: 0.0
                readonly property real oversample: 2.0
                property string hoveredCode: ""
                property string hoveredHitKey: ""
                property string hoveredName: ""
                property int hoveredNodes: 0
                property real lastHoverMs: 0
                property real lastHoverX: -1
                property real lastHoverY: -1

                function clampPan() {
                    var scaledW = mapBox.width * mapBox.zoomScale
                    var scaledH = mapBox.height * mapBox.zoomScale
                    var minX = mapBox.width - scaledW
                    var minY = mapBox.height - scaledH
                    panX = Math.max(minX, Math.min(0, panX))
                    panY = Math.max(minY, Math.min(0, panY))
                }

                function setZoom(nextZoom, anchorX, anchorY) {
                    var z = Math.max(1.0, Math.min(5.0, nextZoom))
                    if (Math.abs(z - zoomScale) < 0.001) return
                    var relX = (anchorX - panX) / zoomScale
                    var relY = (anchorY - panY) / zoomScale
                    zoomScale = z
                    panX = anchorX - relX * zoomScale
                    panY = anchorY - relY * zoomScale
                    clampPan()
                    if (root.visible && root.activeWin() && (hoveredHitKey !== "" || root.selectedCountry !== "")) {
                        hoverCanvas.requestPaint()
                    }
                }

                onPanXChanged: if (root.visible && root.activeWin() && (hoveredHitKey !== "" || root.selectedCountry !== "")) hoverCanvas.requestPaint()
                onPanYChanged: if (root.visible && root.activeWin() && (hoveredHitKey !== "" || root.selectedCountry !== "")) hoverCanvas.requestPaint()

                function pinInfoFor(code) {
                    var pins = pm.mapPins || []
                    var total = 0
                    var active = false
                    for (var i = 0; i < pins.length; i++) {
                        if ((pins[i].country || "").toUpperCase() === code) {
                            total += (pins[i].count || 0)
                            if (pins[i].active) active = true
                        }
                    }
                    return total > 0 ? { country: code, count: total, active: active } : null
                }

                function hitTestCountry(nx, ny) {
                    var hit = pm.hitTestMapCountry(nx, ny)
                    return (hit && (hit.hitKey || hit.code)) ? hit : null
                }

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

                onWidthChanged: clampPan()
                onHeightChanged: clampPan()
                onHoveredCodeChanged: if (root.visible && root.activeWin()) hoverCanvas.requestPaint()
                onHoveredHitKeyChanged: if (root.visible && root.activeWin()) hoverCanvas.requestPaint()

                Item {
                    id: mapViewport
                    x: mapBox.panX
                    y: mapBox.panY
                    width: mapBox.width * mapBox.oversample
                    height: mapBox.height * mapBox.oversample
                    transform: Scale {
                        origin.x: 0
                        origin.y: 0
                        xScale: mapBox.zoomScale / mapBox.oversample
                        yScale: mapBox.zoomScale / mapBox.oversample
                    }

                    // Static Base Layer rendered once at 2x oversample — zoom/pan uses GPU Scale with zero Canvas repaint!
                    Canvas {
                        id: worldCanvas
                        anchors.fill: parent
                        smooth: true
                        antialiasing: true
                        onPaint: {
                            var ctx = getContext("2d")
                            ctx.clearRect(0, 0, width, height)
                            var countries = (root.cachedWorld && root.cachedWorld.length > 0) ? root.cachedWorld : (pm.worldCountries || [])
                            if (countries.length === 0) return

                            var pins = pm.mapPins || []
                            var nodeCountries = {}
                            var activeCountries = {}
                            for (var pi = 0; pi < pins.length; pi++) {
                                var pc = (pins[pi].country || "").toUpperCase()
                                if (pc !== "") {
                                    nodeCountries[pc] = true
                                    if (pins[pi].active) activeCountries[pc] = true
                                }
                            }

                            // 3-pass painting prevents adjacent borderless land fills from overdrawing active country borders
                            ctx.fillStyle = "#1e1e1e"
                            ctx.strokeStyle = "#1e1e1e"
                            ctx.lineWidth = 1.6 * mapBox.oversample
                            for (var c0 = 0; c0 < countries.length; c0++) {
                                var code0 = countries[c0].code || ""
                                if (!nodeCountries[code0] && !activeCountries[code0]) {
                                    mapBox.drawCountryFlat(ctx, countries[c0], width, height)
                                }
                            }

                            ctx.fillStyle = "#2b2c32"
                            ctx.strokeStyle = "#3a3d48"
                            ctx.lineWidth = 1.1 * mapBox.oversample
                            for (var c1 = 0; c1 < countries.length; c1++) {
                                var code1 = countries[c1].code || ""
                                if (nodeCountries[code1] && !activeCountries[code1]) {
                                    mapBox.drawCountryFlat(ctx, countries[c1], width, height)
                                }
                            }

                            ctx.fillStyle = "#175432"
                            ctx.strokeStyle = "#1de966"
                            ctx.lineWidth = 1.3 * mapBox.oversample
                            for (var c2 = 0; c2 < countries.length; c2++) {
                                var code2 = countries[c2].code || ""
                                if (activeCountries[code2]) {
                                    mapBox.drawCountryFlat(ctx, countries[c2], width, height)
                                }
                            }
                        }
                        Component.onCompleted: requestPaint()
                    }
                }

                // Dynamic Hover/Selected Overlay Layer (viewport-sized, never 5x inflated!)
                Canvas {
                    id: hoverCanvas
                    anchors.fill: parent
                    onPaint: {
                        var ctx = getContext("2d")
                        ctx.clearRect(0, 0, width, height)
                        var cs = (root.cachedWorld && root.cachedWorld.length > 0) ? root.cachedWorld : (pm.worldCountries || [])
                        if (cs.length === 0) return
                        var hovKey = mapBox.hoveredHitKey
                        var sel = root.selectedCountry
                        if (hovKey === "" && sel === "") return

                        ctx.save()
                        ctx.translate(mapBox.panX, mapBox.panY)
                        ctx.scale(mapBox.zoomScale, mapBox.zoomScale)
                        for (var i = 0; i < cs.length; i++) {
                            var c = cs[i]
                            var code = c.code || ""
                            var hKey = c.hitKey || code
                            var isSel = (sel !== "" && code === sel)
                            var isHov = (hovKey !== "" && hKey === hovKey)
                            if (!isSel && !isHov) continue

                            ctx.fillStyle = isHov ? (mapBox.hoveredNodes > 0 ? "#315382" : "#3a3a40") : "#28364a"
                            ctx.strokeStyle = isSel ? "#4e97fa" : "#85858e"
                            ctx.lineWidth = (isSel ? 1.8 : 1.4) / mapBox.zoomScale
                            mapBox.drawCountryFlat(ctx, c, mapBox.width, mapBox.height)
                        }
                        ctx.restore()
                    }
                }

                MouseArea {
                    id: mapDragMa
                    anchors.fill: parent
                    hoverEnabled: true
                    cursorShape: mapBox.hoveredCode !== "" ? Qt.PointingHandCursor : Qt.OpenHandCursor
                    property real dragStartX: 0
                    property real dragStartY: 0
                    property bool dragged: false

                    onPressed: function(mouse) {
                        dragStartX = mouse.x; dragStartY = mouse.y; dragged = false
                    }
                    onPositionChanged: function(mouse) {
                        if (pressed) {
                            var dx = mouse.x - dragStartX; var dy = mouse.y - dragStartY
                            dragStartX = mouse.x; dragStartY = mouse.y
                            if (Math.abs(dx) > 2 || Math.abs(dy) > 2) dragged = true
                            mapBox.panX += dx; mapBox.panY += dy
                            mapBox.clampPan()
                        } else {
                            var nowMs = Date.now()
                            if (nowMs - mapBox.lastHoverMs < 32 &&
                                Math.abs(mouse.x - mapBox.lastHoverX) < 3 &&
                                Math.abs(mouse.y - mapBox.lastHoverY) < 3) {
                                return
                            }
                            mapBox.lastHoverMs = nowMs
                            mapBox.lastHoverX = mouse.x
                            mapBox.lastHoverY = mouse.y
                            var nx = (mouse.x - mapBox.panX) / Math.max(1, mapBox.width * mapBox.zoomScale)
                            var ny = (mouse.y - mapBox.panY) / Math.max(1, mapBox.height * mapBox.zoomScale)
                            var hit = mapBox.hitTestCountry(nx, ny)
                            if (hit) {
                                mapBox.hoveredHitKey = hit.hitKey || hit.code || ""
                                mapBox.hoveredCode = hit.code || ""
                                mapBox.hoveredName = hit.name || hit.code || ""
                                var pin = mapBox.pinInfoFor(mapBox.hoveredCode)
                                mapBox.hoveredNodes = pin ? pin.count : 0
                            } else {
                                mapBox.hoveredHitKey = ""; mapBox.hoveredCode = ""; mapBox.hoveredName = ""; mapBox.hoveredNodes = 0
                            }
                        }
                    }
                    onExited: { mapBox.hoveredHitKey = ""; mapBox.hoveredCode = ""; mapBox.hoveredName = ""; mapBox.hoveredNodes = 0 }
                    onClicked: function(mouse) {
                        if (dragged) return
                        var nx = (mouse.x - mapBox.panX) / Math.max(1, mapBox.width * mapBox.zoomScale)
                        var ny = (mouse.y - mapBox.panY) / Math.max(1, mapBox.height * mapBox.zoomScale)
                        var hit = mapBox.hitTestCountry(nx, ny)
                        if (hit && hit.code && hit.code !== "-99") {
                            var cc = hit.code.toUpperCase()
                            root.selectedCountry = (root.selectedCountry === cc) ? "" : cc
                        } else {
                            root.selectedCountry = ""
                        }
                    }
                    onWheel: function(wheel) {
                        var factor = wheel.angleDelta.y > 0 ? 1.25 : 0.8
                        mapBox.setZoom(mapBox.zoomScale * factor, wheel.x, wheel.y)
                        wheel.accepted = true
                    }
                }

                // Minimal Glowing Pins on Map (constant screen pixel size)
                Repeater {
                    model: pm.mapPins || []
                    delegate: Item {
                        x: mapBox.panX + modelData.nx * mapBox.width * mapBox.zoomScale - width / 2
                        y: mapBox.panY + modelData.ny * mapBox.height * mapBox.zoomScale - height / 2
                        width: 18; height: 18

                        Rectangle {
                            anchors.centerIn: parent
                            width: modelData.active ? 16 : (pinMa.containsMouse ? 14 : 10)
                            height: width; radius: width / 2
                            color: modelData.active ? "#1de966" : (root.selectedCountry === modelData.country ? "#fde047" : "#4e97fa")
                            border.color: "#111112"; border.width: 1.5
                            ToolTip.visible: pinMa.containsMouse && Qt.application.arguments.indexOf("--screenshot") < 0
                            ToolTip.text: pm.countryName(modelData.country) + " (" + modelData.count + ")"
                            ToolTip.delay: 150
                            MouseArea {
                                id: pinMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                                onClicked: root.selectedCountry = modelData.country
                            }
                        }
                    }
                }

                // Floating Top-Right Map Actions: Refresh Subscriptions & Refresh Node Locations
                Row {
                    anchors.right: parent.right; anchors.top: parent.top; anchors.margins: 12
                    spacing: 6
                    Rectangle {
                        height: 28; radius: 4; color: subRefMa.containsMouse ? "#253042" : "#e01a1b1f"; border.color: "#363842"
                        implicitWidth: subRefLbl.implicitWidth + 14
                        Label { id: subRefLbl; anchors.centerIn: parent; text: pm.isRu ? "↻ Подписки" : "↻ Refresh Subs"; color: "#89b7ff"; font.pixelSize: 10; font.bold: true }
                        ToolTip.visible: subRefMa.containsMouse
                        ToolTip.text: pm.isRu ? "Обновить все активные подписки и список узлов" : "Refresh all enabled subscriptions and nodes"
                        ToolTip.delay: 300
                        MouseArea { id: subRefMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: pm.refreshAllSubscriptions() }
                    }
                    Rectangle {
                        height: 28; radius: 4; color: geoRefMa.containsMouse ? "#253042" : "#e01a1b1f"; border.color: "#363842"
                        implicitWidth: geoRefLbl.implicitWidth + 14
                        Label { id: geoRefLbl; anchors.centerIn: parent; text: pm.isRu ? "🌍 Локации" : "🌍 Locations"; color: "#1de966"; font.pixelSize: 10; font.bold: true }
                        ToolTip.visible: geoRefMa.containsMouse
                        ToolTip.text: pm.isRu ? "Переопределить страны и координаты всех узлов на карте" : "Re-resolve countries and coordinates for all nodes on the map"
                        ToolTip.delay: 300
                        MouseArea { id: geoRefMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: pm.refreshNodeLocations() }
                    }
                }

                // Floating Top-Left Connection Status Card on Map (1:1 Angular xray-page.html)
                Rectangle {
                    anchors.left: parent.left; anchors.top: parent.top; anchors.margins: 12
                    height: 36; radius: 5
                    color: "#e01a1b1f"; border.color: pm.xrayStatus.connected ? "#195a33" : "#2f313b"
                    implicitWidth: flStatusRow.implicitWidth + 20

                    RowLayout {
                        id: flStatusRow
                        anchors.centerIn: parent
                        spacing: 8
                        Rectangle { width: 8; height: 8; radius: 4; color: pm.xrayStatus.connected ? "#1de966" : "#76767e" }
                        FlagBadge {
                            visible: !!pm.xrayStatus.connected && (pm.xrayStatus.exitCountry || "") !== ""
                            code: pm.xrayStatus.exitCountry || ""
                            badgeWidth: 18; badgeHeight: 12
                        }
                        Label {
                            text: pm.xrayStatus.connected
                                  ? (pm.xrayStatus.nodeName || "Xray Connected") + ((pm.xrayStatus.exitIp || "") !== "" ? (" • " + pm.xrayStatus.exitIp) : "")
                                  : (pm.isRu ? "Xray отключен" : "Xray Disconnected")
                            color: "#ffffff"; font.pixelSize: 11; font.bold: true
                        }
                        Rectangle {
                            id: spBtn
                            readonly property var st: pm.speedTest || ({})
                            readonly property bool hasErr: spBtn.st.ok === false && !!(spBtn.st.error)
                            visible: !!pm.xrayStatus.connected
                            implicitHeight: 22; Layout.preferredHeight: 22; radius: 3
                            color: spBtn.st.running ? "#1e2430" : (spBtn.st.ok ? "#153020" : (spBtn.hasErr ? "#301515" : "#22242a"))
                            border.color: spBtn.st.running ? "#4e97fa" : (spBtn.st.ok ? "#1de966" : (spBtn.hasErr ? "#e04f4f" : "#363842"))
                            implicitWidth: spLbl.implicitWidth + 14
                            Label {
                                id: spLbl; anchors.centerIn: parent
                                text: {
                                    if (spBtn.st.running) return pm.isRu ? "⚡ замер..." : "⚡ testing..."
                                    if (spBtn.st.ok && (spBtn.st.downloadMbps || 0) > 0) return "⚡ " + spBtn.st.downloadMbps.toFixed(1) + (pm.isRu ? " Мбит/с" : " Mbps")
                                    if (spBtn.hasErr) return pm.isRu ? "⚡ ошибка" : "⚡ error"
                                    return pm.isRu ? "⚡ скорость" : "⚡ speed"
                                }
                                color: spBtn.hasErr ? "#ff8888" : "#ffffff"; font.pixelSize: 10; font.bold: true
                            }
                            ToolTip.visible: spBtnMa.containsMouse
                            ToolTip.text: {
                                var s = pm.speedTest || ({})
                                if (s.running) return pm.isRu ? "Идёт замер скорости через VPN..." : "Measuring speed through the VPN..."
                                if (s.ok && (s.downloadMbps || 0) > 0) return (pm.isRu ? "Скорость: " : "Speed: ") + s.downloadMbps.toFixed(1) + (pm.isRu ? " Мбит/с" : " Mbps")
                                if (s.ok === false && s.error) return pm.isRu ? ("Ошибка: " + s.error) : ("Error: " + s.error)
                                return pm.isRu ? "Проверить скорость скачивания через VPN" : "Test download speed through the VPN"
                            }
                            ToolTip.delay: 300
                            MouseArea { id: spBtnMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: pm.runSpeedTest() }
                        }
                        Rectangle {
                            height: 22; radius: 3
                            color: pm.xrayStatus.connected ? "#7a1515" : "#4e97fa"
                            implicitWidth: flBtnLbl.implicitWidth + 14
                            Label {
                                id: flBtnLbl; anchors.centerIn: parent
                                text: pm.xrayStatus.connected ? pm.t("xray.disconnect", pm.lang) : pm.t("xray.connect", pm.lang)
                                color: "#ffffff"; font.pixelSize: 10; font.bold: true
                            }
                            MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: pm.toggleXrayConnect() }
                        }
                    }
                }

                // Floating Hover Country Overlay OR Legend + Zoom Buttons (Bottom-Right, shifts above drawer if open)
                Row {
                    anchors.right: parent.right
                    anchors.bottom: countryDrawer.visible ? countryDrawer.top : parent.bottom
                    anchors.margins: 12
                    spacing: 8

                    Rectangle {
                        visible: mapBox.hoveredName !== ""
                        height: 28; radius: 4; color: "#e01a1b1f"; border.color: mapBox.hoveredNodes > 0 ? "#4e97fa" : "#3a3d48"
                        implicitWidth: hovRow.implicitWidth + 16
                        RowLayout {
                            id: hovRow; anchors.centerIn: parent; spacing: 7
                            FlagBadge { visible: mapBox.hoveredCode !== "" && mapBox.hoveredCode !== "-99"; code: mapBox.hoveredCode; badgeWidth: 20; badgeHeight: 14 }
                            Label {
                                text: mapBox.hoveredName + (mapBox.hoveredNodes > 0 ? (" • " + mapBox.hoveredNodes + (pm.isRu ? " узл." : " nodes")) : "")
                                color: "#ffffff"; font.pixelSize: 11; font.bold: true
                            }
                        }
                    }

                    Row {
                        spacing: 4
                        Repeater {
                            model: [ { txt: "+", fn: "in" }, { txt: "−", fn: "out" }, { txt: "1:1", fn: "reset" } ]
                            delegate: Rectangle {
                                width: 28; height: 28; radius: 4; color: "#e01a1b1f"; border.color: "#363842"
                                Label { anchors.centerIn: parent; text: modelData.txt; color: "#ffffff"; font.pixelSize: 11; font.bold: true }
                                MouseArea {
                                    anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                    onClicked: {
                                        if (modelData.fn === "in") mapBox.setZoom(mapBox.zoomScale * 1.35, mapBox.width / 2, mapBox.height / 2)
                                        else if (modelData.fn === "out") mapBox.setZoom(mapBox.zoomScale / 1.35, mapBox.width / 2, mapBox.height / 2)
                                        else { mapBox.zoomScale = 1.0; mapBox.panX = 0; mapBox.panY = 0 }
                                    }
                                }
                            }
                        }
                    }
                }

                // Bottom Selected Country Panel inside Map (Flag PNG + Country Name + Country Nodes!)
                Rectangle {
                    id: countryDrawer
                    visible: root.selectedCountry !== ""
                    anchors.left: parent.left; anchors.right: parent.right; anchors.bottom: parent.bottom
                    anchors.margins: 12
                    height: 158
                    radius: 6
                    color: "#eb191a1f"
                    border.color: "#4e97fa"

                    ColumnLayout {
                        anchors.fill: parent
                        anchors.margins: 12
                        spacing: 8

                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 10
                            FlagBadge { code: root.selectedCountry; badgeWidth: 28; badgeHeight: 19 }
                            Label {
                                text: pm.countryName(root.selectedCountry) + " (" + root.selectedCountry + ")"
                                color: "#ffffff"; font.pixelSize: 14; font.bold: true
                            }
                            Rectangle {
                                height: 20; radius: 10; color: "#262832"
                                implicitWidth: cdCnt.implicitWidth + 12
                                Label {
                                    id: cdCnt; anchors.centerIn: parent
                                    text: root.filteredNodes(root.selectedCountry).length + (pm.isRu ? " узлов" : " nodes")
                                    color: "#89b7ff"; font.pixelSize: 10; font.bold: true
                                }
                            }
                            Item { Layout.fillWidth: true }
                            Rectangle {
                                width: 24; height: 24; radius: 4; color: "#262830"
                                Label { anchors.centerIn: parent; text: "✕"; color: "#cacaca"; font.pixelSize: 12 }
                                MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.selectedCountry = "" }
                            }
                        }

                        ListView {
                            Layout.fillWidth: true
                            Layout.fillHeight: true
                            orientation: ListView.Horizontal
                            clip: true
                            spacing: 10
                            model: root.filteredNodes(root.selectedCountry)

                            delegate: Rectangle {
                                property bool isAct: !!pm.xrayStatus.connected && pm.xrayStatus.nodeId === modelData.id
                                width: 235; height: ListView.view.height
                                radius: 5
                                color: isAct ? "#153020" : "#22232a"
                                border.color: isAct ? "#1de966" : "#343742"

                                ColumnLayout {
                                    anchors.fill: parent; anchors.margins: 9; spacing: 3
                                    RowLayout {
                                        Layout.fillWidth: true; spacing: 6
                                        FlagBadge { code: modelData.country || ""; badgeWidth: 20; badgeHeight: 14 }
                                        Label { text: modelData.name || modelData.address || "Node"; color: "#ffffff"; font.pixelSize: 12; font.bold: true; elide: Text.ElideRight; Layout.fillWidth: true }
                                        Rectangle {
                                            id: cardSpdBtn
                                            readonly property var spd: (pm.nodeSpeedTests || {})[modelData.id] || ({})
                                            readonly property bool hasErr: cardSpdBtn.spd.ok === false && !!(cardSpdBtn.spd.error)
                                            implicitWidth: Math.max(22, cardSpdLbl.implicitWidth + 8); implicitHeight: 20; Layout.preferredHeight: 20; radius: 3
                                            color: cardSpdBtn.spd.running ? "#1e2430" : (cardSpdBtn.spd.ok ? "#153020" : (cardSpdBtn.hasErr ? "#301515" : "#272933"))
                                            border.color: cardSpdBtn.spd.running ? "#4e97fa" : (cardSpdBtn.spd.ok ? "#1de966" : (cardSpdBtn.hasErr ? "#e04f4f" : "#383b4a"))
                                            Label {
                                                id: cardSpdLbl
                                                anchors.centerIn: parent
                                                text: cardSpdBtn.spd.running ? "…" : ((cardSpdBtn.spd.ok && (cardSpdBtn.spd.minMs || 0) > 0) ? (cardSpdBtn.spd.minMs + "ms") : (cardSpdBtn.hasErr ? "!" : "⚡"))
                                                color: cardSpdBtn.spd.running ? "#89b7ff" : (cardSpdBtn.spd.ok ? "#1de966" : (cardSpdBtn.hasErr ? "#ff8888" : "#89b7ff"))
                                                font.pixelSize: cardSpdBtn.spd.ok && (cardSpdBtn.spd.minMs || 0) > 0 ? 8 : 10
                                            }
                                            ToolTip.visible: cardSpdMa.containsMouse
                                            ToolTip.text: cardSpdBtn.spd.running
                                                          ? (pm.isRu ? ("Проверка (" + (pm.xrayPingMode || "tcp").toUpperCase() + ")...") : ("Checking (" + (pm.xrayPingMode || "tcp").toUpperCase() + ")..."))
                                                          : (cardSpdBtn.spd.ok
                                                             ? (pm.isRu ? ("Пинг [" + (cardSpdBtn.spd.mode || pm.xrayPingMode || "tcp").toUpperCase() + "]: " + cardSpdBtn.spd.minMs + " мс мин / " + cardSpdBtn.spd.avgMs + " мс средн.") : ("Ping [" + (cardSpdBtn.spd.mode || pm.xrayPingMode || "tcp").toUpperCase() + "]: " + cardSpdBtn.spd.minMs + " ms min / " + cardSpdBtn.spd.avgMs + " ms avg"))
                                                             : (cardSpdBtn.hasErr ? (pm.isRu ? ("Ошибка: " + cardSpdBtn.spd.error) : ("Error: " + cardSpdBtn.spd.error)) : (pm.isRu ? ("Проверить задержку узла (" + (pm.xrayPingMode || "tcp").toUpperCase() + ")") : ("Check node latency (" + (pm.xrayPingMode || "tcp").toUpperCase() + ")"))))
                                            ToolTip.delay: 300
                                            MouseArea {
                                                id: cardSpdMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                                                onClicked: pm.checkNodeSpeed(modelData.id)
                                            }
                                        }
                                        Rectangle {
                                            width: 22; height: 20; radius: 3; color: "#272933"; border.color: "#383b4a"
                                            Label { anchors.centerIn: parent; text: "✎"; color: "#89b7ff"; font.pixelSize: 11 }
                                            MouseArea {
                                                anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                                onClicked: pm.openNodeEditor(modelData.id)
                                            }
                                        }
                                    }
                                    Label {
                                        text: (modelData.protocol || "vless").toUpperCase() + " • " + (modelData.address || "") + ":" + (modelData.port || "")
                                        color: "#8e8e98"; font.pixelSize: 10; font.family: "monospace"; elide: Text.ElideRight; Layout.fillWidth: true
                                    }
                                    Item { Layout.fillHeight: true }
                                    Rectangle {
                                        Layout.fillWidth: true; height: 24; radius: 4
                                        color: isAct ? "#7a1515" : "#4e97fa"
                                        Label {
                                            anchors.centerIn: parent
                                            text: isAct ? pm.t("xray.disconnect", pm.lang) : pm.t("xray.connect", pm.lang)
                                            color: "#ffffff"; font.pixelSize: 10; font.bold: true
                                        }
                                        MouseArea {
                                            anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                            onClicked: isAct ? pm.toggleXrayConnect() : pm.connectNode(modelData.id)
                                        }
                                    }
                                }
                            }

                            Label {
                                anchors.centerIn: parent
                                visible: root.filteredNodes(root.selectedCountry).length === 0
                                text: pm.isRu ? "В этой стране пока нет добавленных узлов." : "No Xray nodes available in this country."
                                color: "#787c88"; font.pixelSize: 11
                            }
                        }
                    }
                }
            }

            // RIGHT SIDEBAR: Subscriptions, Country Chips, Server List with Country Flags (330px fixed matching Angular w-96)
            Rectangle {
                Layout.preferredWidth: 330
                Layout.fillHeight: true
                radius: 6
                color: "#16171a"
                border.color: "#25262e"

                ColumnLayout {
                    anchors.fill: parent
                    anchors.margins: 12
                    spacing: 10

                    // Subscriptions section
                    ColumnLayout {
                        Layout.fillWidth: true
                        visible: (pm.xraySubs || []).length > 0
                        spacing: 4
                        Label { text: pm.isRu ? "ПОДПИСКИ" : "SUBSCRIPTIONS"; color: "#767884"; font.pixelSize: 10; font.bold: true }
                        Repeater {
                            model: pm.xraySubs || []
                            delegate: Rectangle {
                                Layout.fillWidth: true; height: 30; radius: 4; color: "#1d1e24"; border.color: "#2a2c36"
                                RowLayout {
                                    anchors.fill: parent; anchors.leftMargin: 8; anchors.rightMargin: 8; spacing: 6
                                    Label { text: (modelData.name || "Sub") + " (" + (modelData.node_count || 0) + ")"; color: "#d4d4dc"; font.pixelSize: 11; elide: Text.ElideRight; Layout.fillWidth: true }
                                    Label {
                                        visible: !!(modelData.hwid && modelData.hwid.length > 0)
                                        text: "HWID"
                                        color: "#89b7ff"; font.pixelSize: 9; font.bold: true
                                        ToolTip.visible: hwidBadgeMa.containsMouse
                                        ToolTip.text: "x-hwid: " + (modelData.hwid || "")
                                        MouseArea { id: hwidBadgeMa; anchors.fill: parent; hoverEnabled: true; acceptedButtons: Qt.NoButton }
                                    }
                                    Label {
                                        text: "🎲"; font.pixelSize: 11
                                        ToolTip.visible: diceMa.containsMouse
                                        ToolTip.text: pm.isRu ? "Сменить HWID на случайный и обновить" : "Assign new random HWID and refresh"
                                        MouseArea { id: diceMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: pm.updateSubscriptionHwid(modelData.id, "", true) }
                                    }
                                    Label { text: "↻"; color: "#4e97fa"; font.pixelSize: 13; MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: pm.refreshSubscription(modelData.id) } }
                                    Label { text: "✕"; color: "#e01d1d"; font.pixelSize: 11; MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: pm.deleteSubscription(modelData.id) } }
                                }
                            }
                        }
                    }

                    // Country Filter Chips with Flags
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 5
                        Label { text: pm.isRu ? "СТРАНЫ" : "COUNTRIES"; color: "#767884"; font.pixelSize: 10; font.bold: true }
                        Flow {
                            Layout.fillWidth: true
                            spacing: 4
                            Rectangle {
                                height: 24; radius: 4
                                color: root.selectedCountry === "" ? "#263348" : "#1d1e24"
                                border.color: root.selectedCountry === "" ? "#4e97fa" : "#2c2e38"
                                implicitWidth: allCcLbl.implicitWidth + 14
                                Label { id: allCcLbl; anchors.centerIn: parent; text: pm.isRu ? "Все" : "All"; color: "#ffffff"; font.pixelSize: 10; font.bold: root.selectedCountry === "" }
                                MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.selectedCountry = "" }
                            }
                            Repeater {
                                model: root.availableCountries()
                                delegate: Rectangle {
                                    height: 24; radius: 4
                                    color: root.selectedCountry === modelData ? "#263348" : "#1d1e24"
                                    border.color: root.selectedCountry === modelData ? "#4e97fa" : "#2c2e38"
                                    implicitWidth: ccChipRow.implicitWidth + 12
                                    RowLayout {
                                        id: ccChipRow; anchors.centerIn: parent; spacing: 5
                                        FlagBadge { code: modelData; badgeWidth: 16; badgeHeight: 11 }
                                        Label { text: modelData; color: "#ffffff"; font.pixelSize: 10; font.bold: root.selectedCountry === modelData }
                                    }
                                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.selectedCountry = (root.selectedCountry === modelData ? "" : modelData) }
                                }
                            }
                        }
                    }

                    TextField {
                        Layout.fillWidth: true; height: 30
                        placeholderText: pm.isRu ? "Поиск узла..." : "Search nodes..."
                        placeholderTextColor: "#66666e"; color: "#ffffff"; font.pixelSize: 11
                        onTextChanged: root.nodeSearch = text
                        background: Rectangle { color: "#121214"; radius: 4; border.color: parent.activeFocus ? "#4e97fa" : "#2c2c30" }
                    }

                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 6
                        Label {
                            text: (pm.isRu ? "УЗЛЫ" : "NODES") + " (" + root.filteredNodes().length + ")"
                            color: "#767884"; font.pixelSize: 10; font.bold: true
                            Layout.fillWidth: true
                        }
                        Row {
                            spacing: 3
                            Repeater {
                                model: [
                                    { id: "icmp", label: "ICMP" },
                                    { id: "tcp",  label: "TCP" },
                                    { id: "http", label: "HTTP(S)" }
                                ]
                                delegate: Rectangle {
                                    height: 19; radius: 3
                                    implicitWidth: pmLbl.implicitWidth + 10
                                    color: (pm.xrayPingMode || "tcp") === modelData.id ? "#22344f" : "#1c1d24"
                                    border.color: (pm.xrayPingMode || "tcp") === modelData.id ? "#4e97fa" : "#2b2d37"
                                    Label {
                                        id: pmLbl; anchors.centerIn: parent
                                        text: modelData.label
                                        color: (pm.xrayPingMode || "tcp") === modelData.id ? "#cfe4ff" : "#888a96"
                                        font.pixelSize: 9; font.bold: (pm.xrayPingMode || "tcp") === modelData.id
                                    }
                                    MouseArea {
                                        anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                        onClicked: pm.setXrayPingMode(modelData.id)
                                    }
                                }
                            }
                        }
                    }

                    ListView {
                        Layout.fillWidth: true
                        Layout.fillHeight: true
                        clip: true
                        cacheBuffer: 800
                        spacing: 6
                        model: root.filteredNodes()
                        ScrollBar.vertical: PmScrollBar {}
                        PmWheelHelper {}

                        delegate: Rectangle {
                            property bool isAct: !!pm.xrayStatus.connected && pm.xrayStatus.nodeId === modelData.id
                            width: ListView.view.width
                            height: 58
                            radius: 5
                            color: isAct ? "#142a1d" : (srvMa.containsMouse ? "#25262c" : "#1c1d22")
                            border.color: isAct ? "#1de966" : (srvMa.containsMouse ? "#4e97fa" : "#282932")

                            MouseArea {
                                id: srvMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                                onClicked: isAct ? pm.toggleXrayConnect() : pm.connectNode(modelData.id)
                            }

                            RowLayout {
                                anchors.fill: parent; anchors.margins: 10; spacing: 8
                                FlagBadge { code: modelData.country || ""; badgeWidth: 28; badgeHeight: 19 }
                                ColumnLayout {
                                    Layout.fillWidth: true; spacing: 2
                                    Label { text: modelData.name || modelData.address || "Node"; color: "#ffffff"; font.pixelSize: 12; font.bold: true; elide: Text.ElideRight; Layout.fillWidth: true }
                                    Label {
                                        text: (modelData.protocol || "vless").toUpperCase() + " • " + (modelData.address || "") + ":" + (modelData.port || "")
                                        color: "#7e8290"; font.pixelSize: 10; font.family: "monospace"; elide: Text.ElideRight; Layout.fillWidth: true
                                    }
                                }
                                Rectangle {
                                    id: pingBadge
                                    readonly property var spd: (pm.nodeSpeedTests || {})[modelData.id] || ({})
                                    visible: !pingBadge.spd.ok && (modelData.pingMs || 0) > 0
                                    implicitHeight: 18; Layout.preferredHeight: 18; radius: 3; color: "#22242b"
                                    implicitWidth: pingL.implicitWidth + 8
                                    Label { id: pingL; anchors.centerIn: parent; text: modelData.pingMs + "ms"; color: modelData.pingMs < 120 ? "#1de966" : "#e9d81d"; font.pixelSize: 9 }
                                }
                                Rectangle {
                                    id: nodeSpdBtn
                                    readonly property var spd: (pm.nodeSpeedTests || {})[modelData.id] || ({})
                                    readonly property bool hasErr: nodeSpdBtn.spd.ok === false && !!(nodeSpdBtn.spd.error)
                                    implicitWidth: Math.max(24, nodeSpLbl.implicitWidth + 10); implicitHeight: 24; Layout.preferredHeight: 24; radius: 4
                                    color: nodeSpdBtn.spd.running ? "#1e2430" : (nodeSpdBtn.spd.ok ? "#153020" : (nodeSpdBtn.hasErr ? "#301515" : "#252730"))
                                    border.color: nodeSpdBtn.spd.running ? "#4e97fa" : (nodeSpdBtn.spd.ok ? "#1de966" : (nodeSpdBtn.hasErr ? "#e04f4f" : "#383b4a"))
                                    Label {
                                        id: nodeSpLbl
                                        anchors.centerIn: parent
                                        text: nodeSpdBtn.spd.running ? "…" : ((nodeSpdBtn.spd.ok && (nodeSpdBtn.spd.minMs || 0) > 0) ? (nodeSpdBtn.spd.minMs + "ms") : (nodeSpdBtn.hasErr ? "!" : "⚡"))
                                        color: nodeSpdBtn.spd.running ? "#89b7ff" : (nodeSpdBtn.spd.ok ? "#1de966" : (nodeSpdBtn.hasErr ? "#ff8888" : "#89b7ff"))
                                        font.pixelSize: nodeSpdBtn.spd.ok && (nodeSpdBtn.spd.minMs || 0) > 0 ? 9 : 11
                                    }
                                    ToolTip.visible: nodeSpMa.containsMouse
                                    ToolTip.text: nodeSpdBtn.spd.running
                                                  ? (pm.isRu ? ("Проверка (" + (pm.xrayPingMode || "tcp").toUpperCase() + ")...") : ("Checking (" + (pm.xrayPingMode || "tcp").toUpperCase() + ")..."))
                                                  : (nodeSpdBtn.spd.ok
                                                     ? (pm.isRu ? ("Пинг [" + (nodeSpdBtn.spd.mode || pm.xrayPingMode || "tcp").toUpperCase() + "]: " + nodeSpdBtn.spd.minMs + " мс мин / " + nodeSpdBtn.spd.avgMs + " мс средн.") : ("Ping [" + (nodeSpdBtn.spd.mode || pm.xrayPingMode || "tcp").toUpperCase() + "]: " + nodeSpdBtn.spd.minMs + " ms min / " + nodeSpdBtn.spd.avgMs + " ms avg"))
                                                     : (nodeSpdBtn.hasErr ? (pm.isRu ? ("Ошибка: " + nodeSpdBtn.spd.error) : ("Error: " + nodeSpdBtn.spd.error)) : (pm.isRu ? ("Проверить задержку узла (" + (pm.xrayPingMode || "tcp").toUpperCase() + ")") : ("Check node latency (" + (pm.xrayPingMode || "tcp").toUpperCase() + ")"))))
                                    ToolTip.delay: 300
                                    MouseArea {
                                        id: nodeSpMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                                        onClicked: pm.checkNodeSpeed(modelData.id)
                                    }
                                }
                                Rectangle {
                                    width: 24; height: 24; radius: 4; color: "#252730"; border.color: "#383b4a"
                                    Label { anchors.centerIn: parent; text: "✎"; color: "#89b7ff"; font.pixelSize: 11 }
                                    MouseArea {
                                        anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                        onClicked: pm.openNodeEditor(modelData.id)
                                    }
                                }
                            }
                        }

                        Label {
                            anchors.centerIn: parent
                            visible: root.filteredNodes().length === 0
                            text: pm.isRu ? "Узлы не найдены." : "No Xray nodes found."
                            color: "#76767e"; font.pixelSize: 12
                        }
                    }
                }
            }
        }
    }
}
