import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

Rectangle {
    id: wizard
    anchors.fill: parent
    color: "#cc09090c"
    z: 960
    visible: false

    // 3 clean steps covering 9 simple settings
    property int step: 0
    // Step 1: Protection & Behavior
    property string pickedScenario: "balanced"
    property bool blockInbound: false
    property bool blockP2P: false
    property bool autoStartBypass: true
    property bool autoUpdates: true
    // Step 2: DPI Bypass
    property string pickedDpi: "native"
    property bool smartScope: true
    property bool runAutotune: true
    property bool enableWatchdog: true
    // Step 3: Ultra Routing & Secure DNS
    property string pickedRouting: "ru_direct" // keep | ru_direct | blocked_only | gaming_split | all_vpn
    property bool routeAiVpn: true
    property bool routeGamesDirect: true
    property bool routeTorrentsDirect: true
    property string pickedDns: "keep" // keep | cloudflare | quad9 | adguard

    function openWizard() {
        step = 0
        visible = true
        forceActiveFocus()
    }

    function dismiss() {
        pm.markQuickSetupDone()
        visible = false
    }

    Keys.onEscapePressed: if (visible) dismiss()

    function applyAll() {
        // 1. Scenario & base protection
        if (pickedScenario !== "") {
            pm.applyScenario(pickedScenario)
        }
        pm.updateSetting("filter/blockInbound", blockInbound)
        pm.updateSetting("filter/blockP2P", blockP2P)
        pm.updateSetting("core/automaticUpdates", autoUpdates)
        pm.updateSetting("zapret/autoUpdate", autoUpdates)
        pm.updateSetting("zapret/autoStart", autoStartBypass && pickedDpi !== "off")

        // 2. DPI Bypass
        pm.updateSetting("zapret/smartScope", smartScope)
        if (pickedDpi === "off") {
            pm.stopZapret()
        } else {
            pm.updateSetting("zapret/flavor", pickedDpi)
            pm.setZapretWatchdog(enableWatchdog, false)
            if (runAutotune) {
                pm.startZapretAutotune(pickedDpi, true, true, true, "fast", false, false)
            } else {
                pm.startZapret()
            }
        }

        // 3. Ultra Routing preset + extra toggles
        if (pickedRouting !== "keep") {
            var extras = []
            if (routeAiVpn) {
                extras.push("+ geosite:openai")
                extras.push("+ geosite:anthropic")
                extras.push("+ geosite:google-gemini")
                extras.push("+ geosite:xai")
                extras.push("+ .grok.com")
                extras.push("+ .x.ai")
            }
            if (routeGamesDirect) {
                extras.push("- geosite:category-games")
                extras.push("- geosite:steam")
            }
            if (routeTorrentsDirect) {
                extras.push("- protocol:bittorrent")
            }
            pm.applyRoutingPreset(pickedRouting, extras)
        }

        // 4. Encrypted DNS
        if (pickedDns === "cloudflare") {
            pm.updateSetting("dns/nameservers", ["https://cloudflare-dns.com/dns-query?ip=1.1.1.1&name=Cloudflare", "https://cloudflare-dns.com/dns-query?ip=1.0.0.1&name=Cloudflare"])
        } else if (pickedDns === "quad9") {
            pm.updateSetting("dns/nameservers", ["https://dns.quad9.net/dns-query?ip=9.9.9.9&name=Quad9"])
        } else if (pickedDns === "adguard") {
            pm.updateSetting("dns/nameservers", ["https://dns.adguard-dns.com/dns-query?ip=94.140.14.14&name=AdGuard"])
        }

        pm.markQuickSetupDone()
        visible = false
    }

    MouseArea { anchors.fill: parent; onClicked: wizard.dismiss() }

    Rectangle {
        anchors.centerIn: parent
        width: Math.min(parent.width - 40, 620)
        implicitHeight: Math.min(parent.height - 40, wizCol.implicitHeight + 36)
        radius: 10
        color: "#18191e"
        border.color: "#364460"
        MouseArea { anchors.fill: parent; onClicked: function(m) { m.accepted = true } }

        ColumnLayout {
            id: wizCol
            anchors.fill: parent
            anchors.margins: 18
            spacing: 12

            RowLayout {
                Layout.fillWidth: true
                Label {
                    text: pm.isRu ? "✨ Мастер быстрой настройки Portmaster" : "✨ Portmaster Quick Setup Wizard"
                    color: "#ffffff"; font.pixelSize: 16; font.bold: true
                }
                Item { Layout.fillWidth: true }
                Label {
                    text: (pm.isRu ? "Шаг " : "Step ") + (wizard.step + 1) + " / 3"
                    color: "#8ab8f8"; font.pixelSize: 12; font.bold: true
                }
                Rectangle {
                    width: 24; height: 24; radius: 4; color: "#25262e"
                    Label { anchors.centerIn: parent; text: "×"; color: "#cacaca"; font.pixelSize: 14 }
                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: wizard.dismiss() }
                }
            }

            // STEP 0: Protection, Privacy & Auto-Updates (4 items)
            ColumnLayout {
                visible: wizard.step === 0
                Layout.fillWidth: true
                spacing: 8
                Label {
                    text: pm.isRu ? "1. Профиль защиты и базовые настройки" : "1. Protection Profile & Defaults"
                    color: "#d4d4dc"; font.pixelSize: 13; font.bold: true
                }
                Repeater {
                    model: [
                        { id: "balanced", titleRu: "Обычный (Рекомендуется)", titleEn: "Balanced (Recommended)", descRu: "Защита от трекеров и угроз без лишних блокировок.", descEn: "Balanced privacy and tracker blocking without breakage." },
                        { id: "gaming", titleRu: "Игры", titleEn: "Gaming", descRu: "Минимальная задержка и открытые игровые порты (Game Filter).", descEn: "Lowest latency with Game Filter ports enabled." },
                        { id: "privacy", titleRu: "Максимум приватности", titleEn: "Strict Privacy", descRu: "Строгий контроль входящих соединений и утечек.", descEn: "Strict inbound and leak protection." }
                    ]
                    delegate: Rectangle {
                        Layout.fillWidth: true; implicitHeight: s0Col.implicitHeight + 14; radius: 6
                        property bool sel: wizard.pickedScenario === modelData.id
                        color: sel ? "#172b47" : "#202127"; border.color: sel ? "#4e97fa" : "#2e3038"
                        ColumnLayout {
                            id: s0Col; anchors.fill: parent; anchors.margins: 7; spacing: 2
                            Label { text: pm.isRu ? modelData.titleRu : modelData.titleEn; color: "#ffffff"; font.pixelSize: 12; font.bold: true }
                            Label { Layout.fillWidth: true; wrapMode: Text.WordWrap; text: pm.isRu ? modelData.descRu : modelData.descEn; color: "#9e9ea8"; font.pixelSize: 11 }
                        }
                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: wizard.pickedScenario = modelData.id }
                    }
                }
                Rectangle {
                    Layout.fillWidth: true; implicitHeight: baseOptsCol.implicitHeight + 14; radius: 6
                    color: "#14151a"; border.color: "#262832"
                    ColumnLayout {
                        id: baseOptsCol; anchors.fill: parent; anchors.margins: 8; spacing: 6
                        PmCheckBox { text: pm.isRu ? "Блокировать входящие подключения из сети" : "Block unsolicited inbound connections"; checked: wizard.blockInbound; onToggled: wizard.blockInbound = checked }
                        PmCheckBox { text: pm.isRu ? "Блокировать P2P / торрент-трафик" : "Block P2P / torrent traffic"; checked: wizard.blockP2P; onToggled: wizard.blockP2P = checked }
                        PmCheckBox { text: pm.isRu ? "Автозапуск обхода блокировок при старте системы" : "Auto-start DPI bypass on boot"; checked: wizard.autoStartBypass; onToggled: wizard.autoStartBypass = checked }
                        PmCheckBox { text: pm.isRu ? "Автоматические обновления Portmaster и баз" : "Automatic Portmaster & database updates"; checked: wizard.autoUpdates; onToggled: wizard.autoUpdates = checked }
                    }
                }
            }

            // STEP 1: DPI Bypass Engine & Watchdog (2 items)
            ColumnLayout {
                visible: wizard.step === 1
                Layout.fillWidth: true
                spacing: 8
                Label {
                    text: pm.isRu ? "2. Обход блокировок DPI (YouTube, Discord и др.)" : "2. DPI Bypass (YouTube, Discord, etc.)"
                    color: "#d4d4dc"; font.pixelSize: 13; font.bold: true
                }
                Repeater {
                    model: [
                        { id: "native", titleRu: "Portmaster DPI (Встроенный Rust — Рекомендуется)", titleEn: "Portmaster DPI (Built-in Rust — Recommended)", descRu: "Работает мгновенно без скачивания бинарников и без конфликта с фаерволом на Windows и Linux.", descEn: "Zero external binaries, no WinDivert conflict, instant start on Windows & Linux." },
                        { id: "zapret2", titleRu: "Zapret v2 (nfqws2 / winws2)", titleEn: "Zapret v2 (nfqws2 / winws2)", descRu: "Пакетный движок для сложных провайдеров. На Linux идеален, на Windows ставит фильтр на паузу.", descEn: "Packet-level DPI desync. Ideal on Linux; pauses Windows firewall while active." },
                        { id: "byedpi", titleRu: "ByeDPI (внешний ciadpi)", titleEn: "ByeDPI (external ciadpi)", descRu: "Внешний userspace SOCKS5-движок с банком из 32 стратегий ByeByeDPI.", descEn: "External userspace SOCKS5 engine with 32 ByeByeDPI strategies." },
                        { id: "off", titleRu: "Не включать обход DPI", titleEn: "Keep DPI Bypass Disabled", descRu: "Обычный режим без модификации пакетов.", descEn: "Standard mode without DPI circumvention." }
                    ]
                    delegate: Rectangle {
                        Layout.fillWidth: true; implicitHeight: s1Col.implicitHeight + 14; radius: 6
                        property bool sel: wizard.pickedDpi === modelData.id
                        color: sel ? "#153325" : "#202127"; border.color: sel ? "#1de966" : "#2e3038"
                        ColumnLayout {
                            id: s1Col; anchors.fill: parent; anchors.margins: 7; spacing: 2
                            Label { text: pm.isRu ? modelData.titleRu : modelData.titleEn; color: "#ffffff"; font.pixelSize: 12; font.bold: true }
                            Label { Layout.fillWidth: true; wrapMode: Text.WordWrap; text: pm.isRu ? modelData.descRu : modelData.descEn; color: "#9e9ea8"; font.pixelSize: 11 }
                        }
                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: wizard.pickedDpi = modelData.id }
                    }
                }
                Rectangle {
                    visible: wizard.pickedDpi !== "off"
                    Layout.fillWidth: true; implicitHeight: dpiOptsCol.implicitHeight + 14; radius: 6
                    color: "#14151a"; border.color: "#262832"
                    ColumnLayout {
                        id: dpiOptsCol; anchors.fill: parent; anchors.margins: 8; spacing: 6
                        PmCheckBox { text: pm.isRu ? "Не трогать обычные сайты и банки (Умный список доменов)" : "Keep banking & normal sites untouched (Smart Scope)"; checked: wizard.smartScope; onToggled: wizard.smartScope = checked }
                        PmCheckBox { text: pm.isRu ? "Сразу запустить быстрый автоподбор лучшей стратегии" : "Run fast strategy auto-tune right after setup"; checked: wizard.runAutotune; onToggled: wizard.runAutotune = checked }
                        PmCheckBox { text: pm.isRu ? "Включить Watchdog (автопереключение стратегии при сбое)" : "Enable Watchdog self-healing auto-switch"; checked: wizard.enableWatchdog; onToggled: wizard.enableWatchdog = checked }
                    }
                }
            }

            // STEP 2: Ultra Routing Presets & Encrypted DNS (3 items)
            ColumnLayout {
                visible: wizard.step === 2
                Layout.fillWidth: true
                spacing: 8
                Label {
                    text: pm.isRu ? "3. Ультра-маршрутизация Xray VPN и защищённый DNS" : "3. Ultra Xray Routing & Encrypted DNS"
                    color: "#d4d4dc"; font.pixelSize: 13; font.bold: true
                }
                Flow {
                    Layout.fillWidth: true; spacing: 6
                    Repeater {
                        model: [
                            { id: "ru_direct", label: pm.isRu ? "РФ напрямую, остальное VPN" : "RU Direct, Rest VPN" },
                            { id: "blocked_only", label: pm.isRu ? "Только заблок. + ИИ в VPN" : "Blocked + AI Only" },
                            { id: "gaming_split", label: pm.isRu ? "Игры + РФ напрямую" : "Games + RU Direct" },
                            { id: "all_vpn", label: pm.isRu ? "Всё через VPN" : "All via VPN" },
                            { id: "keep", label: pm.isRu ? "Не менять" : "Keep Current" }
                        ]
                        delegate: Rectangle {
                            height: 28; radius: 5; width: rtLbl.implicitWidth + 16
                            property bool sel: wizard.pickedRouting === modelData.id
                            color: sel ? "#173b66" : "#22232a"; border.color: sel ? "#4e97fa" : "#32343e"
                            Label { id: rtLbl; anchors.centerIn: parent; text: modelData.label; color: sel ? "#ffffff" : "#b8b8c4"; font.pixelSize: 11; font.bold: sel }
                            MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: wizard.pickedRouting = modelData.id }
                        }
                    }
                }
                Rectangle {
                    visible: wizard.pickedRouting !== "keep"
                    Layout.fillWidth: true; implicitHeight: rtExtraFlow.implicitHeight + 14; radius: 6
                    color: "#14151a"; border.color: "#262832"
                    Flow {
                        id: rtExtraFlow; anchors.fill: parent; anchors.margins: 8; spacing: 12
                        PmCheckBox { text: pm.isRu ? "ИИ (ChatGPT/Claude/Gemini/Grok) → VPN" : "AI (ChatGPT/Claude/Gemini/Grok) → VPN"; checked: wizard.routeAiVpn; onToggled: wizard.routeAiVpn = checked }
                        PmCheckBox { text: pm.isRu ? "Steam и игры → Напрямую" : "Steam & Games → Direct"; checked: wizard.routeGamesDirect; onToggled: wizard.routeGamesDirect = checked }
                        PmCheckBox { text: pm.isRu ? "Торренты → Напрямую" : "Torrents → Direct"; checked: wizard.routeTorrentsDirect; onToggled: wizard.routeTorrentsDirect = checked }
                    }
                }
                Label {
                    text: pm.isRu ? "Защищённый DNS (DoH):" : "Encrypted DNS (DoH):"
                    color: "#9e9ea8"; font.pixelSize: 11; font.bold: true
                }
                Flow {
                    Layout.fillWidth: true; spacing: 6
                    Repeater {
                        model: [
                            { id: "keep", label: pm.isRu ? "Оставить текущий" : "Keep Current" },
                            { id: "cloudflare", label: "Cloudflare (1.1.1.1)" },
                            { id: "quad9", label: "Quad9 (9.9.9.9)" },
                            { id: "adguard", label: pm.isRu ? "AdGuard (+ блок рекламы)" : "AdGuard (+ AdBlock)" }
                        ]
                        delegate: Rectangle {
                            height: 28; radius: 5; width: dnsLbl.implicitWidth + 16
                            property bool sel: wizard.pickedDns === modelData.id
                            color: sel ? "#153629" : "#22232a"; border.color: sel ? "#1de966" : "#32343e"
                            Label { id: dnsLbl; anchors.centerIn: parent; text: modelData.label; color: sel ? "#ffffff" : "#b8b8c4"; font.pixelSize: 11; font.bold: sel }
                            MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: wizard.pickedDns = modelData.id }
                        }
                    }
                }
            }

            // Navigation Footer
            RowLayout {
                Layout.fillWidth: true
                spacing: 8
                Rectangle {
                    visible: wizard.step > 0
                    height: 30; radius: 5; color: "#25262e"; border.color: "#383a44"
                    implicitWidth: backLbl.implicitWidth + 18
                    Label { id: backLbl; anchors.centerIn: parent; text: pm.isRu ? "← Назад" : "← Back"; color: "#d4d4dc"; font.pixelSize: 11 }
                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: wizard.step -= 1 }
                }
                Rectangle {
                    visible: wizard.step === 0
                    height: 30; radius: 5; color: "#25262e"; border.color: "#383a44"
                    implicitWidth: skipLbl.implicitWidth + 18
                    Label { id: skipLbl; anchors.centerIn: parent; text: pm.isRu ? "Пропустить" : "Skip"; color: "#9e9ea8"; font.pixelSize: 11 }
                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: wizard.dismiss() }
                }
                Item { Layout.fillWidth: true }
                Rectangle {
                    visible: wizard.step < 2
                    height: 30; radius: 5; color: "#173b66"; border.color: "#4e97fa"
                    implicitWidth: nextLbl.implicitWidth + 20
                    Label { id: nextLbl; anchors.centerIn: parent; text: pm.isRu ? "Далее →" : "Next →"; color: "#ffffff"; font.pixelSize: 11; font.bold: true }
                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: wizard.step += 1 }
                }
                Rectangle {
                    visible: wizard.step === 2
                    height: 30; radius: 5; color: "#153d26"; border.color: "#1de966"
                    implicitWidth: finLbl.implicitWidth + 22
                    Label { id: finLbl; anchors.centerIn: parent; text: pm.isRu ? "Применить всё" : "Apply All"; color: "#ffffff"; font.pixelSize: 11; font.bold: true }
                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: wizard.applyAll() }
                }
            }
        }
    }
}
