import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

Rectangle {
    id: modal
    anchors.fill: parent
    color: "#cc09090b"
    z: 950
    visible: !!pm.editingNode && (pm.editingNode.id || "") !== ""

    signal openRuleBuilder()

    property string nodeId: ""
    property string nameVal: ""
    property string protoVal: "vless"
    property string addrVal: ""
    property string portVal: "443"
    property string credVal: ""
    property string passVal: ""
    property string methodVal: "auto"
    property string shareLinkVal: ""
    property string encVal: "none"
    property string secVal: "tls"
    property string netVal: "raw"
    property string sniVal: ""
    property string hostVal: ""
    property string pathVal: ""
    property string flowVal: ""
    property string svcVal: ""
    property string hdrTypeVal: "none"
    property string xhttpModeVal: "auto"
    property string xhttpExtraVal: ""
    property bool grpcMultiVal: false
    property string grpcAuthVal: ""
    property string kcpSeedVal: ""
    property string wsHeartbeatVal: "0"
    property string fpVal: ""
    property string alpnVal: ""
    property string pbkVal: ""
    property string sidVal: ""
    property string spxVal: ""
    property string pcsVal: ""
    property string vcnVal: ""
    property string echVal: ""
    property bool muxEnabledVal: false
    property string muxConcVal: "8"
    property bool fragmentVal: false
    property bool tfoVal: false
    property string keepAliveVal: "0"
    property string headersJsonVal: ""
    property string pluginVal: ""
    property string pluginOptsVal: ""
    property string hyObfsVal: ""
    property string hyObfsPassVal: ""
    property string hyPinVal: ""
    property string hyMportVal: ""
    property string wgPubVal: ""
    property string wgPskVal: ""
    property string wgAddrVal: ""
    property string wgDnsVal: ""
    property string wgMtuVal: "1420"
    property string wgKeepAliveVal: "25"
    property string wgJcVal: ""
    property string wgJminVal: ""
    property string wgJmaxVal: ""
    property string wgS1Val: ""
    property string wgS2Val: ""
    property string wgS3Val: ""
    property string wgS4Val: ""
    property string wgH1Val: ""
    property string wgH2Val: ""
    property string wgH3Val: ""
    property string wgH4Val: ""
    property string wgI1Val: ""
    property string wgI2Val: ""
    property string wgI3Val: ""
    property string wgI4Val: ""
    property string wgI5Val: ""
    property string presetVal: "default"
    property bool ignoreLanVal: false
    property var rulesList: []
    property string newRuleInput: ""

    Connections {
        target: pm
        function onEditingNodeChanged() {
            var n = pm.editingNode || ({})
            modal.nodeId = n.id || ""
            modal.nameVal = n.name || ""
            modal.protoVal = n.protocol || "vless"
            modal.addrVal = n.address || ""
            modal.portVal = String(n.port || 443)
            modal.credVal = ""
            modal.passVal = ""
            modal.methodVal = n.method || ""
            modal.shareLinkVal = ""
            modal.encVal = (n.encryption && n.encryption !== "") ? n.encryption : "none"
            modal.secVal = n.security || "none"
            modal.netVal = n.network || "raw"
            modal.sniVal = n.sni || ""
            modal.hostVal = n.host || ""
            modal.pathVal = n.path || ""
            modal.flowVal = n.flow || ""
            modal.svcVal = n.serviceName || ""
            modal.hdrTypeVal = (n.headerType && n.headerType !== "") ? n.headerType : "none"
            modal.xhttpModeVal = (n.xhttpMode && n.xhttpMode !== "") ? n.xhttpMode : "auto"
            modal.xhttpExtraVal = n.xhttpExtra || ""
            modal.grpcMultiVal = !!n.grpcMultiMode
            modal.grpcAuthVal = n.grpcAuthority || ""
            modal.kcpSeedVal = n.kcpSeed || ""
            modal.wsHeartbeatVal = String(n.wsHeartbeatPeriod || 0)
            modal.fpVal = n.fingerprint || ""
            modal.alpnVal = (n.alpn && n.alpn.length > 0) ? n.alpn.join(",") : ""
            modal.pbkVal = n.realityPublicKey || ""
            modal.sidVal = n.realityShortId || ""
            modal.spxVal = n.realitySpiderX || ""
            modal.pcsVal = n.pinnedPeerCert || ""
            modal.vcnVal = n.verifyPeerCertByName || ""
            modal.echVal = n.echConfigList || ""
            modal.muxEnabledVal = !!n.muxEnabled
            modal.muxConcVal = String((n.muxConcurrency !== undefined && n.muxConcurrency !== 0) ? n.muxConcurrency : 8)
            modal.fragmentVal = !!n.fragmentEnabled
            modal.tfoVal = !!n.tcpFastOpen
            modal.keepAliveVal = String(n.tcpKeepAliveInterval || 0)
            var hdrs = n.headers || ({})
            var hdrKeys = Object.keys(hdrs)
            modal.headersJsonVal = hdrKeys.length > 0 ? JSON.stringify(hdrs) : ""
            modal.pluginVal = n.plugin || ""
            modal.pluginOptsVal = n.pluginOpts || ""
            modal.hyObfsVal = n.hyObfs || ""
            modal.hyObfsPassVal = n.hyObfsPassword || ""
            modal.hyPinVal = n.hyPin || ""
            modal.hyMportVal = n.hyMport || ""
            modal.wgPubVal = n.wgPublicKey || ""
            modal.wgPskVal = n.wgPreSharedKey || ""
            modal.wgAddrVal = (n.wgAddresses && n.wgAddresses.length > 0) ? n.wgAddresses.join(",") : ""
            modal.wgDnsVal = (n.wgDns && n.wgDns.length > 0) ? n.wgDns.join(",") : ""
            modal.wgMtuVal = String(n.wgMtu || 1420)
            modal.wgKeepAliveVal = String(n.wgKeepAlive || 25)
            modal.wgJcVal = (n.wgJc && n.wgJc > 0) ? String(n.wgJc) : ""
            modal.wgJminVal = (n.wgJmin && n.wgJmin > 0) ? String(n.wgJmin) : ""
            modal.wgJmaxVal = (n.wgJmax && n.wgJmax > 0) ? String(n.wgJmax) : ""
            modal.wgS1Val = (n.wgS1 && n.wgS1 > 0) ? String(n.wgS1) : ""
            modal.wgS2Val = (n.wgS2 && n.wgS2 > 0) ? String(n.wgS2) : ""
            modal.wgS3Val = (n.wgS3 && n.wgS3 > 0) ? String(n.wgS3) : ""
            modal.wgS4Val = (n.wgS4 && n.wgS4 > 0) ? String(n.wgS4) : ""
            modal.wgH1Val = n.wgH1 || ""
            modal.wgH2Val = n.wgH2 || ""
            modal.wgH3Val = n.wgH3 || ""
            modal.wgH4Val = n.wgH4 || ""
            modal.wgI1Val = n.wgI1 || ""
            modal.wgI2Val = n.wgI2 || ""
            modal.wgI3Val = n.wgI3 || ""
            modal.wgI4Val = n.wgI4 || ""
            modal.wgI5Val = n.wgI5 || ""
            modal.presetVal = (n.rulePreset && n.rulePreset !== "") ? n.rulePreset : "default"
            modal.ignoreLanVal = !!n.ignoreLan
            modal.rulesList = (n.routingRules || []).slice(0)
        }
    }

    function appendNodeRule(rule) {
        var r = (rule || "").trim()
        if (r === "") return
        var copy = (rulesList || []).slice(0)
        if (copy.indexOf(r) < 0) copy.push(r)
        rulesList = copy
    }

    MouseArea { anchors.fill: parent; onClicked: pm.clearEditingNode() }

    Rectangle {
        anchors.centerIn: parent
        width: Math.min(parent.width - 40, 820)
        height: Math.min(parent.height - 40, 720)
        radius: 8
        color: "#18191e"
        border.color: "#4e97fa"

        MouseArea { anchors.fill: parent; onClicked: function(m) { m.accepted = true } }

        ColumnLayout {
            anchors.fill: parent
            anchors.margins: 18
            spacing: 12

            RowLayout {
                Layout.fillWidth: true
                Label {
                    text: (pm.isRu ? "Редактор узла Xray: " : "Xray Node Editor: ") + modal.nameVal
                    color: "#ffffff"; font.pixelSize: 16; font.bold: true; elide: Text.ElideRight; Layout.fillWidth: true
                }
                Rectangle {
                    height: 26; radius: 4; color: "#3d1414"; border.color: "#7a2424"
                    implicitWidth: delLbl.implicitWidth + 14
                    Label { id: delLbl; anchors.centerIn: parent; text: pm.isRu ? "Удалить узел" : "Delete Node"; color: "#ff8888"; font.pixelSize: 11 }
                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: pm.deleteNode(modal.nodeId) }
                }
                Rectangle {
                    width: 26; height: 26; radius: 4; color: "#25262e"
                    Label { anchors.centerIn: parent; text: "✕"; color: "#cacaca"; font.pixelSize: 12 }
                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: pm.clearEditingNode() }
                }
            }

            Flickable {
                Layout.fillWidth: true
                Layout.fillHeight: true
                clip: true
                contentHeight: formCol.implicitHeight + 12
                ScrollBar.vertical: PmScrollBar {}
                PmWheelHelper {}

                ColumnLayout {
                    id: formCol
                    width: parent.width - 10
                    spacing: 10

                    GridLayout {
                        Layout.fillWidth: true
                        columns: 2
                        columnSpacing: 12
                        rowSpacing: 8

                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: pm.isRu ? "Название" : "Name"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.nameVal; onTextChanged: modal.nameVal = text
                                color: "#ffffff"; font.pixelSize: 12
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }

                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: pm.isRu ? "Протокол" : "Protocol"; color: "#9e9ea6"; font.pixelSize: 10 }
                            Flow {
                                Layout.fillWidth: true; spacing: 4
                                Repeater {
                                    model: ["vless", "trojan", "vmess", "shadowsocks", "hysteria", "tuic", "anytls", "wireguard", "socks", "http"]
                                    delegate: Rectangle {
                                        height: 26; radius: 4; implicitWidth: pL.implicitWidth + 10
                                        color: modal.protoVal === modelData ? "#1c3354" : "#222329"
                                        border.color: modal.protoVal === modelData ? "#4e97fa" : "#343640"
                                        Label { id: pL; anchors.centerIn: parent; text: modelData.toUpperCase(); color: "#ffffff"; font.pixelSize: 9; font.bold: modal.protoVal === modelData }
                                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: modal.protoVal = modelData }
                                    }
                                }
                            }
                        }

                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: pm.isRu ? "Адрес / Сервер" : "Server Address"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.addrVal; onTextChanged: modal.addrVal = text
                                color: "#ffffff"; font.pixelSize: 12; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }

                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: pm.isRu ? "Порт" : "Port"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.portVal; onTextChanged: modal.portVal = text
                                color: "#ffffff"; font.pixelSize: 12; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }
                    }

                    RowLayout {
                        Layout.fillWidth: true; spacing: 10
                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label {
                                text: (modal.protoVal === "socks" || modal.protoVal === "http")
                                      ? (pm.isRu ? "Логин (пусто = без изменений)" : "Username (blank = keep)")
                                      : (modal.protoVal === "tuic"
                                         ? (pm.isRu ? "UUID (пусто = без изменений)" : "UUID (blank = keep)")
                                         : (modal.protoVal === "wireguard"
                                            ? (pm.isRu ? "Новый PrivateKey (пусто = сохранить)" : "New PrivateKey (blank = keep)")
                                            : (pm.isRu ? "Новый UUID / Пароль (оставьте пустым, чтобы сохранить текущий)" : "New UUID / Password (leave blank to keep current)")))
                                color: "#9e9ea6"; font.pixelSize: 10
                            }
                            TextField {
                                Layout.fillWidth: true; text: modal.credVal; onTextChanged: modal.credVal = text
                                echoMode: TextInput.Password
                                placeholderText: !!pm.editingNode.hasCredential ? "••••••••••••" : ""
                                placeholderTextColor: "#666670"; color: "#ffffff"; font.pixelSize: 12; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }
                        ColumnLayout {
                            visible: modal.protoVal === "socks" || modal.protoVal === "http" || modal.protoVal === "tuic"
                            Layout.fillWidth: true; spacing: 3
                            Label {
                                text: pm.isRu ? "Пароль (пусто = без изменений)" : "Password (blank = keep)"
                                color: "#9e9ea6"; font.pixelSize: 10
                            }
                            TextField {
                                Layout.fillWidth: true; text: modal.passVal; onTextChanged: modal.passVal = text
                                echoMode: TextInput.Password
                                placeholderText: !!pm.editingNode.hasCredential ? "••••••••••••" : ""
                                placeholderTextColor: "#666670"; color: "#ffffff"; font.pixelSize: 12; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }
                    }

                    // Protocol-specific Cipher / Shadowsocks Plugin / Hysteria 2 / WireGuard
                    ColumnLayout {
                        visible: modal.protoVal === "shadowsocks" || modal.protoVal === "vmess"
                        Layout.fillWidth: true; spacing: 6
                        Label {
                            text: pm.isRu ? "Метод шифрования (Cipher / Method)" : "Encryption Cipher / Method"
                            color: "#9e9ea6"; font.pixelSize: 10
                        }
                        Flow {
                            Layout.fillWidth: true; spacing: 4
                            Repeater {
                                model: modal.protoVal === "shadowsocks"
                                       ? ["aes-256-gcm", "aes-128-gcm", "chacha20-poly1305", "2022-blake3-aes-256-gcm", "2022-blake3-chacha20-poly1305"]
                                       : ["auto", "aes-128-gcm", "chacha20-poly1305", "none", "zero"]
                                delegate: Rectangle {
                                    height: 24; radius: 4; implicitWidth: mL.implicitWidth + 10
                                    color: modal.methodVal === modelData ? "#1c3354" : "#222329"
                                    border.color: modal.methodVal === modelData ? "#4e97fa" : "#343640"
                                    Label { id: mL; anchors.centerIn: parent; text: modelData; color: "#ffffff"; font.pixelSize: 9; font.family: "monospace" }
                                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: modal.methodVal = modelData }
                                }
                            }
                        }
                        TextField {
                            Layout.fillWidth: true; text: modal.methodVal; onTextChanged: modal.methodVal = text
                            placeholderText: modal.protoVal === "shadowsocks" ? "aes-256-gcm" : "auto"
                            placeholderTextColor: "#545662"; color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                            background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                        }
                        GridLayout {
                            visible: modal.protoVal === "shadowsocks"
                            Layout.fillWidth: true; columns: 2; columnSpacing: 10; rowSpacing: 4
                            ColumnLayout {
                                Layout.fillWidth: true; spacing: 2
                                Label { text: pm.isRu ? "SS Плагин (xray-rust не поддерживает)" : "SS Plugin (dropped on xray-rust)"; color: "#9e9ea6"; font.pixelSize: 10 }
                                TextField {
                                    Layout.fillWidth: true; text: modal.pluginVal; onTextChanged: modal.pluginVal = text
                                    color: "#ffffff"; font.pixelSize: 10; font.family: "monospace"
                                    background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                                }
                            }
                            ColumnLayout {
                                Layout.fillWidth: true; spacing: 2
                                Label { text: "Plugin Opts"; color: "#9e9ea6"; font.pixelSize: 10 }
                                TextField {
                                    Layout.fillWidth: true; text: modal.pluginOptsVal; onTextChanged: modal.pluginOptsVal = text
                                    color: "#ffffff"; font.pixelSize: 10; font.family: "monospace"
                                    background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                                }
                            }
                        }
                    }

                    GridLayout {
                        visible: modal.protoVal === "hysteria"
                        Layout.fillWidth: true; columns: 2; columnSpacing: 10; rowSpacing: 6
                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: pm.isRu ? "Hysteria2 Obfs" : "Hysteria2 Obfs"; color: "#9e9ea6"; font.pixelSize: 10 }
                            Flow {
                                Layout.fillWidth: true; spacing: 4
                                Repeater {
                                    model: ["", "salamander", "gecko"]
                                    delegate: Rectangle {
                                        height: 24; radius: 4; implicitWidth: hoL.implicitWidth + 10
                                        color: modal.hyObfsVal === modelData ? "#1c3354" : "#222329"
                                        border.color: modal.hyObfsVal === modelData ? "#4e97fa" : "#343640"
                                        Label { id: hoL; anchors.centerIn: parent; text: modelData === "" ? (pm.isRu ? "Нет" : "None") : modelData; color: "#ffffff"; font.pixelSize: 10 }
                                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: modal.hyObfsVal = modelData }
                                    }
                                }
                            }
                        }
                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: pm.isRu ? "Пароль Obfs" : "Obfs Password"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.hyObfsPassVal; onTextChanged: modal.hyObfsPassVal = text
                                color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }
                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: "Hysteria2 Pin SHA-256"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.hyPinVal; onTextChanged: modal.hyPinVal = text
                                color: "#ffffff"; font.pixelSize: 10; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }
                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: pm.isRu ? "Диапазон портов (Port Hopping, mport)" : "Port Hopping (mport)"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.hyMportVal; onTextChanged: modal.hyMportVal = text
                                placeholderText: "20000-50000"
                                placeholderTextColor: "#545662"; color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }
                    }

                    GridLayout {
                        visible: modal.protoVal === "wireguard"
                        Layout.fillWidth: true; columns: 2; columnSpacing: 10; rowSpacing: 6
                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: "WireGuard Peer Public Key"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.wgPubVal; onTextChanged: modal.wgPubVal = text
                                color: "#ffffff"; font.pixelSize: 10; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }
                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: "PreShared Key (PSK)"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.wgPskVal; onTextChanged: modal.wgPskVal = text
                                color: "#ffffff"; font.pixelSize: 10; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }
                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: pm.isRu ? "Локальные адреса (CIDR через запятую)" : "Local Addresses (CSV)"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.wgAddrVal; onTextChanged: modal.wgAddrVal = text
                                placeholderText: "10.0.0.2/32"
                                placeholderTextColor: "#545662"; color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }
                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: pm.isRu ? "DNS туннеля (через запятую)" : "Tunnel DNS (CSV)"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.wgDnsVal; onTextChanged: modal.wgDnsVal = text
                                placeholderText: "1.1.1.1,1.0.0.1"
                                placeholderTextColor: "#545662"; color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }
                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: "MTU"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.wgMtuVal; onTextChanged: modal.wgMtuVal = text
                                color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }
                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: "Persistent KeepAlive (sec)"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.wgKeepAliveVal; onTextChanged: modal.wgKeepAliveVal = text
                                color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }
                    }

                    Rectangle {
                        id: awgSectionBox
                        visible: modal.protoVal === "wireguard"
                        Layout.fillWidth: true
                        implicitHeight: awgCol.implicitHeight + 16
                        radius: 6
                        color: "#15161b"
                        border.color: "#2a2d3a"

                        ColumnLayout {
                            id: awgCol
                            anchors.fill: parent
                            anchors.margins: 8
                            spacing: 8

                            RowLayout {
                                Layout.fillWidth: true
                                spacing: 8
                                Label {
                                    text: pm.isRu ? "AmneziaWG / Мусорные пакеты WireGuard" : "AmneziaWG / WireGuard Junk Packets"
                                    color: "#89b7ff"; font.pixelSize: 11; font.bold: true
                                    Layout.fillWidth: true
                                }
                                Rectangle {
                                    id: wgJunkPresetBtn
                                    height: 22; radius: 4; color: "#19304d"; border.color: "#4e97fa"
                                    implicitWidth: wgJunkPresetLbl.implicitWidth + 14
                                    Label {
                                        id: wgJunkPresetLbl; anchors.centerIn: parent
                                        text: pm.isRu ? "🎲 Случайный мусор (WG)" : "🎲 Random WG Junk"
                                        color: "#cfe4ff"; font.pixelSize: 10; font.bold: true
                                    }
                                    MouseArea {
                                        anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                        onClicked: {
                                            function randInt(lo, hi) { return Math.floor(Math.random() * (hi - lo + 1)) + lo }
                                            var jc = randInt(3, 8)
                                            var jmin = randInt(30, 90)
                                            var jmax = randInt(jmin + 25, Math.min(jmin + 120, 400))
                                            modal.wgJcVal = String(jc)
                                            modal.wgJminVal = String(jmin)
                                            modal.wgJmaxVal = String(jmax)
                                            modal.wgS1Val = ""
                                            modal.wgS2Val = ""
                                            modal.wgS3Val = ""
                                            modal.wgS4Val = ""
                                            modal.wgH1Val = ""
                                            modal.wgH2Val = ""
                                            modal.wgH3Val = ""
                                            modal.wgH4Val = ""
                                            modal.wgI1Val = ""
                                            modal.wgI2Val = ""
                                            modal.wgI3Val = ""
                                            modal.wgI4Val = ""
                                            modal.wgI5Val = ""
                                        }
                                    }
                                }
                                Rectangle {
                                    id: awgResetBtn
                                    height: 22; radius: 4; color: "#26262b"; border.color: "#383842"
                                    implicitWidth: awgResetLbl.implicitWidth + 14
                                    Label {
                                        id: awgResetLbl; anchors.centerIn: parent
                                        text: pm.isRu ? "Сбросить AWG" : "Reset AWG"
                                        color: "#cacaca"; font.pixelSize: 10
                                    }
                                    MouseArea {
                                        anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                        onClicked: {
                                            modal.wgJcVal = ""; modal.wgJminVal = ""; modal.wgJmaxVal = ""
                                            modal.wgS1Val = ""; modal.wgS2Val = ""; modal.wgS3Val = ""; modal.wgS4Val = ""
                                            modal.wgH1Val = ""; modal.wgH2Val = ""; modal.wgH3Val = ""; modal.wgH4Val = ""
                                            modal.wgI1Val = ""; modal.wgI2Val = ""; modal.wgI3Val = ""; modal.wgI4Val = ""; modal.wgI5Val = ""
                                        }
                                    }
                                }
                            }

                            Label {
                                Layout.fillWidth: true; wrapMode: Text.WordWrap
                                text: pm.isRu
                                      ? "Для обычного WG оставьте S1-S4 и H1-H4 пустыми и задайте только Jc/Jmin/Jmax или I1-I5."
                                      : "For standard WG servers, leave S1-S4 and H1-H4 empty and set only Jc/Jmin/Jmax or I1-I5."
                                color: "#7f8290"; font.pixelSize: 10
                            }

                            GridLayout {
                                Layout.fillWidth: true; columns: 3; columnSpacing: 8; rowSpacing: 6
                                ColumnLayout {
                                    Layout.fillWidth: true; spacing: 2
                                    Label { text: "Jc (0-128)"; color: "#9e9ea6"; font.pixelSize: 10 }
                                    TextField {
                                        Layout.fillWidth: true; text: modal.wgJcVal; onTextChanged: modal.wgJcVal = text
                                        placeholderText: "0"; placeholderTextColor: "#545662"
                                        color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                        background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                                    }
                                }
                                ColumnLayout {
                                    Layout.fillWidth: true; spacing: 2
                                    Label { text: "Jmin (0-1280)"; color: "#9e9ea6"; font.pixelSize: 10 }
                                    TextField {
                                        Layout.fillWidth: true; text: modal.wgJminVal; onTextChanged: modal.wgJminVal = text
                                        placeholderText: "0"; placeholderTextColor: "#545662"
                                        color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                        background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                                    }
                                }
                                ColumnLayout {
                                    Layout.fillWidth: true; spacing: 2
                                    Label { text: "Jmax (0-1280)"; color: "#9e9ea6"; font.pixelSize: 10 }
                                    TextField {
                                        Layout.fillWidth: true; text: modal.wgJmaxVal; onTextChanged: modal.wgJmaxVal = text
                                        placeholderText: "0"; placeholderTextColor: "#545662"
                                        color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                        background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                                    }
                                }
                            }

                            GridLayout {
                                Layout.fillWidth: true; columns: 4; columnSpacing: 8; rowSpacing: 6
                                ColumnLayout {
                                    Layout.fillWidth: true; spacing: 2
                                    Label { text: "S1"; color: "#9e9ea6"; font.pixelSize: 10 }
                                    TextField {
                                        Layout.fillWidth: true; text: modal.wgS1Val; onTextChanged: modal.wgS1Val = text
                                        placeholderText: "0"; placeholderTextColor: "#545662"
                                        color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                        background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                                    }
                                }
                                ColumnLayout {
                                    Layout.fillWidth: true; spacing: 2
                                    Label { text: "S2"; color: "#9e9ea6"; font.pixelSize: 10 }
                                    TextField {
                                        Layout.fillWidth: true; text: modal.wgS2Val; onTextChanged: modal.wgS2Val = text
                                        placeholderText: "0"; placeholderTextColor: "#545662"
                                        color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                        background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                                    }
                                }
                                ColumnLayout {
                                    Layout.fillWidth: true; spacing: 2
                                    Label { text: "S3"; color: "#9e9ea6"; font.pixelSize: 10 }
                                    TextField {
                                        Layout.fillWidth: true; text: modal.wgS3Val; onTextChanged: modal.wgS3Val = text
                                        placeholderText: "0"; placeholderTextColor: "#545662"
                                        color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                        background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                                    }
                                }
                                ColumnLayout {
                                    Layout.fillWidth: true; spacing: 2
                                    Label { text: "S4"; color: "#9e9ea6"; font.pixelSize: 10 }
                                    TextField {
                                        Layout.fillWidth: true; text: modal.wgS4Val; onTextChanged: modal.wgS4Val = text
                                        placeholderText: "0"; placeholderTextColor: "#545662"
                                        color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                        background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                                    }
                                }
                                ColumnLayout {
                                    Layout.fillWidth: true; spacing: 2
                                    Label { text: "H1 (num/range)"; color: "#9e9ea6"; font.pixelSize: 10 }
                                    TextField {
                                        Layout.fillWidth: true; text: modal.wgH1Val; onTextChanged: modal.wgH1Val = text
                                        placeholderText: "100-200"; placeholderTextColor: "#545662"
                                        color: "#ffffff"; font.pixelSize: 10; font.family: "monospace"
                                        background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                                    }
                                }
                                ColumnLayout {
                                    Layout.fillWidth: true; spacing: 2
                                    Label { text: "H2"; color: "#9e9ea6"; font.pixelSize: 10 }
                                    TextField {
                                        Layout.fillWidth: true; text: modal.wgH2Val; onTextChanged: modal.wgH2Val = text
                                        placeholderText: "0"; placeholderTextColor: "#545662"
                                        color: "#ffffff"; font.pixelSize: 10; font.family: "monospace"
                                        background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                                    }
                                }
                                ColumnLayout {
                                    Layout.fillWidth: true; spacing: 2
                                    Label { text: "H3"; color: "#9e9ea6"; font.pixelSize: 10 }
                                    TextField {
                                        Layout.fillWidth: true; text: modal.wgH3Val; onTextChanged: modal.wgH3Val = text
                                        placeholderText: "0"; placeholderTextColor: "#545662"
                                        color: "#ffffff"; font.pixelSize: 10; font.family: "monospace"
                                        background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                                    }
                                }
                                ColumnLayout {
                                    Layout.fillWidth: true; spacing: 2
                                    Label { text: "H4"; color: "#9e9ea6"; font.pixelSize: 10 }
                                    TextField {
                                        Layout.fillWidth: true; text: modal.wgH4Val; onTextChanged: modal.wgH4Val = text
                                        placeholderText: "0"; placeholderTextColor: "#545662"
                                        color: "#ffffff"; font.pixelSize: 10; font.family: "monospace"
                                        background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                                    }
                                }
                            }

                            ColumnLayout {
                                Layout.fillWidth: true; spacing: 4
                                Label { text: "I1 - I5 (CPS templates, optional)"; color: "#9e9ea6"; font.pixelSize: 10 }
                                TextField {
                                    Layout.fillWidth: true; text: modal.wgI1Val; onTextChanged: modal.wgI1Val = text
                                    placeholderText: "I1: e.g. <b 0xc0ffee><r 16>"; placeholderTextColor: "#545662"
                                    color: "#ffffff"; font.pixelSize: 10; font.family: "monospace"
                                    background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                                }
                                GridLayout {
                                    Layout.fillWidth: true; columns: 2; columnSpacing: 8; rowSpacing: 4
                                    TextField {
                                        Layout.fillWidth: true; text: modal.wgI2Val; onTextChanged: modal.wgI2Val = text
                                        placeholderText: "I2"; placeholderTextColor: "#545662"
                                        color: "#ffffff"; font.pixelSize: 10; font.family: "monospace"
                                        background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                                    }
                                    TextField {
                                        Layout.fillWidth: true; text: modal.wgI3Val; onTextChanged: modal.wgI3Val = text
                                        placeholderText: "I3"; placeholderTextColor: "#545662"
                                        color: "#ffffff"; font.pixelSize: 10; font.family: "monospace"
                                        background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                                    }
                                    TextField {
                                        Layout.fillWidth: true; text: modal.wgI4Val; onTextChanged: modal.wgI4Val = text
                                        placeholderText: "I4"; placeholderTextColor: "#545662"
                                        color: "#ffffff"; font.pixelSize: 10; font.family: "monospace"
                                        background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                                    }
                                    TextField {
                                        Layout.fillWidth: true; text: modal.wgI5Val; onTextChanged: modal.wgI5Val = text
                                        placeholderText: "I5"; placeholderTextColor: "#545662"
                                        color: "#ffffff"; font.pixelSize: 10; font.family: "monospace"
                                        background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                                    }
                                }
                            }
                        }
                    }

                    ColumnLayout {
                        Layout.fillWidth: true; spacing: 3
                        Label {
                            text: pm.isRu ? "Заменить ссылкой целиком (опционально: vless:// vmess:// trojan:// ss:// hy2:// wg://)" : "Replace from Share Link (optional URI)"
                            color: "#9e9ea6"; font.pixelSize: 10
                        }
                        TextField {
                            Layout.fillWidth: true; text: modal.shareLinkVal; onTextChanged: modal.shareLinkVal = text
                            placeholderText: pm.isRu ? "Вставьте новую URI-ссылку, если нужно заменить весь конфиг..." : "Paste URI if replacing entire node config..."
                            placeholderTextColor: "#545662"; color: "#89b7ff"; font.pixelSize: 11; font.family: "monospace"
                            background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                        }
                    }

                    // Transport & Security Selectors
                    Rectangle { Layout.fillWidth: true; height: 1; color: "#272832" }
                    Label {
                        text: pm.isRu ? "Транспорт и протокол V2Ray / Xray" : "V2Ray / Xray Transport & Protocol"
                        color: "#ffffff"; font.pixelSize: 12; font.bold: true
                    }

                    GridLayout {
                        Layout.fillWidth: true
                        columns: 2
                        columnSpacing: 12
                        rowSpacing: 8

                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: pm.isRu ? "Безопасность (TLS)" : "Security"; color: "#9e9ea6"; font.pixelSize: 10 }
                            Flow {
                                Layout.fillWidth: true; spacing: 4
                                Repeater {
                                    model: ["none", "tls", "reality"]
                                    delegate: Rectangle {
                                        height: 26; radius: 4; implicitWidth: sL.implicitWidth + 12
                                        color: modal.secVal === modelData ? "#1c3354" : "#222329"
                                        border.color: modal.secVal === modelData ? "#4e97fa" : "#343640"
                                        Label { id: sL; anchors.centerIn: parent; text: modelData.toUpperCase(); color: "#ffffff"; font.pixelSize: 10; font.bold: modal.secVal === modelData }
                                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: modal.secVal = modelData }
                                    }
                                }
                            }
                        }

                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: pm.isRu ? "Транспорт (Network)" : "Network"; color: "#9e9ea6"; font.pixelSize: 10 }
                            Flow {
                                Layout.fillWidth: true; spacing: 4
                                Repeater {
                                    model: ["raw", "ws", "grpc", "httpupgrade", "xhttp", "kcp"]
                                    delegate: Rectangle {
                                        height: 26; radius: 4; implicitWidth: nL.implicitWidth + 10
                                        color: modal.netVal === modelData ? "#1c3354" : "#222329"
                                        border.color: modal.netVal === modelData ? "#4e97fa" : "#343640"
                                        Label { id: nL; anchors.centerIn: parent; text: modelData.toUpperCase(); color: "#ffffff"; font.pixelSize: 10; font.bold: modal.netVal === modelData }
                                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: modal.netVal = modelData }
                                    }
                                }
                            }
                        }

                        ColumnLayout {
                            visible: modal.protoVal === "vless" || modal.flowVal !== ""
                            Layout.fillWidth: true; spacing: 3
                            Label { text: "Flow (XTLS Vision)"; color: "#9e9ea6"; font.pixelSize: 10 }
                            Flow {
                                Layout.fillWidth: true; spacing: 4
                                Repeater {
                                    model: [
                                        { id: "", label: pm.isRu ? "Нет" : "None" },
                                        { id: "xtls-rprx-vision", label: "vision" },
                                        { id: "xtls-rprx-vision-udp443", label: "vision-udp443" }
                                    ]
                                    delegate: Rectangle {
                                        height: 24; radius: 4; implicitWidth: flL.implicitWidth + 10
                                        color: modal.flowVal === modelData.id ? "#1c3354" : "#222329"
                                        border.color: modal.flowVal === modelData.id ? "#4e97fa" : "#343640"
                                        Label { id: flL; anchors.centerIn: parent; text: modelData.label; color: "#ffffff"; font.pixelSize: 10 }
                                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: modal.flowVal = modelData.id }
                                    }
                                }
                            }
                        }

                        ColumnLayout {
                            visible: modal.protoVal === "vless"
                            Layout.fillWidth: true; spacing: 3
                            Label { text: pm.isRu ? "Шифрование VLESS (encryption)" : "VLESS Encryption"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.encVal; onTextChanged: modal.encVal = text
                                placeholderText: "none"
                                placeholderTextColor: "#60606a"; color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }

                        ColumnLayout {
                            visible: modal.netVal === "ws" || modal.netVal === "httpupgrade" || modal.netVal === "xhttp" || modal.netVal === "raw"
                            Layout.fillWidth: true; spacing: 3
                            Label { text: "Host / HTTP Header"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.hostVal; onTextChanged: modal.hostVal = text
                                color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }

                        ColumnLayout {
                            visible: modal.netVal === "ws" || modal.netVal === "httpupgrade" || modal.netVal === "xhttp" || modal.netVal === "raw"
                            Layout.fillWidth: true; spacing: 3
                            Label { text: "Path"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.pathVal; onTextChanged: modal.pathVal = text
                                placeholderText: "/"
                                placeholderTextColor: "#60606a"; color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }
                    }

                    // Transport-Specific Options (XHTTP / gRPC / KCP / RAW / WebSocket)
                    RowLayout {
                        visible: modal.netVal === "raw"
                        Layout.fillWidth: true; spacing: 10
                        Label { text: "RAW Header:"; color: "#9e9ea6"; font.pixelSize: 10 }
                        Row {
                            spacing: 4
                            Repeater {
                                model: ["none", "http"]
                                delegate: Rectangle {
                                    height: 24; radius: 4; implicitWidth: rhL.implicitWidth + 12
                                    color: modal.hdrTypeVal === modelData ? "#1c3354" : "#222329"
                                    border.color: modal.hdrTypeVal === modelData ? "#4e97fa" : "#343640"
                                    Label { id: rhL; anchors.centerIn: parent; text: modelData; color: "#ffffff"; font.pixelSize: 10 }
                                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: modal.hdrTypeVal = modelData }
                                }
                            }
                        }
                    }

                    ColumnLayout {
                        visible: modal.netVal === "xhttp"
                        Layout.fillWidth: true; spacing: 6
                        RowLayout {
                            Layout.fillWidth: true; spacing: 10
                            Label { text: "XHTTP Mode:"; color: "#9e9ea6"; font.pixelSize: 10 }
                            Flow {
                                Layout.fillWidth: true; spacing: 4
                                Repeater {
                                    model: ["auto", "packet-up", "stream-up", "stream-one"]
                                    delegate: Rectangle {
                                        height: 24; radius: 4; implicitWidth: xhmL.implicitWidth + 10
                                        color: modal.xhttpModeVal === modelData ? "#1c3354" : "#222329"
                                        border.color: modal.xhttpModeVal === modelData ? "#4e97fa" : "#343640"
                                        Label { id: xhmL; anchors.centerIn: parent; text: modelData; color: "#ffffff"; font.pixelSize: 10 }
                                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: modal.xhttpModeVal = modelData }
                                    }
                                }
                            }
                        }
                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: pm.isRu ? "XHTTP Extra JSON (xmux, scMaxEachPostBytes, noSSEHeader)" : "XHTTP Extra JSON"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.xhttpExtraVal; onTextChanged: modal.xhttpExtraVal = text
                                placeholderText: "{\"noSSEHeader\":false,\"xmux\":{\"maxConcurrency\":\"16-32\"}}"
                                placeholderTextColor: "#545662"; color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }
                    }

                    GridLayout {
                        visible: modal.netVal === "grpc"
                        Layout.fillWidth: true; columns: 3; columnSpacing: 10; rowSpacing: 6
                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: "gRPC Service Name"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.svcVal; onTextChanged: modal.svcVal = text
                                color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }
                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: "gRPC Authority"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.grpcAuthVal; onTextChanged: modal.grpcAuthVal = text
                                color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }
                        ColumnLayout {
                            spacing: 4
                            Label { text: "gRPC MultiMode"; color: "#9e9ea6"; font.pixelSize: 10 }
                            PmSwitch { checked: modal.grpcMultiVal; onToggled: modal.grpcMultiVal = checked }
                        }
                    }

                    ColumnLayout {
                        visible: modal.netVal === "kcp"
                        Layout.fillWidth: true; spacing: 6
                        RowLayout {
                            Layout.fillWidth: true; spacing: 8
                            Label { text: "mKCP Obfuscation:"; color: "#9e9ea6"; font.pixelSize: 10 }
                            Flow {
                                Layout.fillWidth: true; spacing: 4
                                Repeater {
                                    model: ["none", "srtp", "utp", "wechat-video", "dtls", "wireguard"]
                                    delegate: Rectangle {
                                        height: 24; radius: 4; implicitWidth: khL.implicitWidth + 10
                                        color: modal.hdrTypeVal === modelData ? "#1c3354" : "#222329"
                                        border.color: modal.hdrTypeVal === modelData ? "#4e97fa" : "#343640"
                                        Label { id: khL; anchors.centerIn: parent; text: modelData; color: "#ffffff"; font.pixelSize: 10 }
                                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: modal.hdrTypeVal = modelData }
                                    }
                                }
                            }
                        }
                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: "mKCP Seed"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.kcpSeedVal; onTextChanged: modal.kcpSeedVal = text
                                color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }
                    }

                    RowLayout {
                        visible: modal.netVal === "ws"
                        Layout.fillWidth: true; spacing: 10
                        Label { text: pm.isRu ? "WebSocket Heartbeat (сек, 0=выкл):" : "WS Heartbeat Period (sec):"; color: "#9e9ea6"; font.pixelSize: 10 }
                        TextField {
                            Layout.preferredWidth: 100; text: modal.wsHeartbeatVal; onTextChanged: modal.wsHeartbeatVal = text
                            color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                            background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                        }
                    }

                    // TLS / REALITY Security Parameters
                    Rectangle { visible: modal.secVal !== "none"; Layout.fillWidth: true; height: 1; color: "#272832" }
                    Label {
                        visible: modal.secVal !== "none"
                        text: modal.secVal === "reality" ? "REALITY & uTLS" : "TLS & uTLS"
                        color: "#ffffff"; font.pixelSize: 12; font.bold: true
                    }

                    GridLayout {
                        visible: modal.secVal !== "none"
                        Layout.fillWidth: true; columns: 2; columnSpacing: 12; rowSpacing: 8

                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: "SNI (Server Name)"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.sniVal; onTextChanged: modal.sniVal = text
                                color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }

                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: "ALPN (comma-separated, e.g. h2,http/1.1)"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.alpnVal; onTextChanged: modal.alpnVal = text
                                placeholderText: "h2,http/1.1"
                                placeholderTextColor: "#545662"; color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }

                        ColumnLayout {
                            Layout.columnSpan: 2; Layout.fillWidth: true; spacing: 3
                            Label { text: "uTLS Fingerprint (fp)"; color: "#9e9ea6"; font.pixelSize: 10 }
                            Flow {
                                Layout.fillWidth: true; spacing: 4
                                Repeater {
                                    model: ["", "chrome", "firefox", "safari", "ios", "android", "edge", "random", "randomized"]
                                    delegate: Rectangle {
                                        height: 24; radius: 4; implicitWidth: fpL.implicitWidth + 10
                                        color: modal.fpVal === modelData ? "#1c3354" : "#222329"
                                        border.color: modal.fpVal === modelData ? "#4e97fa" : "#343640"
                                        Label { id: fpL; anchors.centerIn: parent; text: modelData === "" ? (pm.isRu ? "По ум." : "Auto") : modelData; color: "#ffffff"; font.pixelSize: 10 }
                                        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: modal.fpVal = modelData }
                                    }
                                }
                            }
                        }
                    }

                    GridLayout {
                        visible: modal.secVal === "tls"
                        Layout.fillWidth: true; columns: 3; columnSpacing: 10; rowSpacing: 6
                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: "Pinned Cert SHA-256 (pcs)"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.pcsVal; onTextChanged: modal.pcsVal = text
                                color: "#ffffff"; font.pixelSize: 10; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }
                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: "Verify Cert Name (vcn)"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.vcnVal; onTextChanged: modal.vcnVal = text
                                color: "#ffffff"; font.pixelSize: 10; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }
                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: "ECH Config List (ech)"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.echVal; onTextChanged: modal.echVal = text
                                color: "#ffffff"; font.pixelSize: 10; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }
                    }

                    GridLayout {
                        visible: modal.secVal === "reality"
                        Layout.fillWidth: true; columns: 3; columnSpacing: 10; rowSpacing: 6
                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: "Reality Public Key (pbk)"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.pbkVal; onTextChanged: modal.pbkVal = text
                                color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }
                        ColumnLayout {
                            Layout.preferredWidth: 130; spacing: 3
                            Label { text: "Short ID (sid)"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.sidVal; onTextChanged: modal.sidVal = text
                                color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }
                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 3
                            Label { text: "SpiderX (spx)"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.fillWidth: true; text: modal.spxVal; onTextChanged: modal.spxVal = text
                                placeholderText: "/"
                                placeholderTextColor: "#545662"; color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }
                    }

                    ColumnLayout {
                        visible: modal.netVal === "ws" || modal.netVal === "httpupgrade" || modal.netVal === "xhttp"
                        Layout.fillWidth: true; spacing: 3
                        Label { text: pm.isRu ? "Произвольные HTTP-заголовки (JSON, опционально)" : "Custom HTTP Headers (JSON object, optional)"; color: "#9e9ea6"; font.pixelSize: 10 }
                        TextField {
                            Layout.fillWidth: true; text: modal.headersJsonVal; onTextChanged: modal.headersJsonVal = text
                            placeholderText: "{\"User-Agent\":\"Mozilla/5.0\"}"
                            placeholderTextColor: "#545662"; color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                            background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                        }
                    }

                    // Mux, TLS Fragmentation & Sockopt
                    Rectangle { Layout.fillWidth: true; height: 1; color: "#272832" }
                    Label {
                        text: pm.isRu ? "Оптимизация сокетов, Mux и анти-DPI (Fragment)" : "Socket Options, Mux & Anti-DPI (Fragment)"
                        color: "#ffffff"; font.pixelSize: 12; font.bold: true
                    }

                    Flow {
                        Layout.fillWidth: true; spacing: 18

                        RowLayout {
                            spacing: 6
                            PmSwitch { checked: modal.muxEnabledVal; onToggled: modal.muxEnabledVal = checked }
                            Label { text: "Mux.cool"; color: "#dcdce4"; font.pixelSize: 11 }
                        }
                        RowLayout {
                            visible: modal.muxEnabledVal
                            spacing: 6
                            Label { text: pm.isRu ? "Потоков:" : "Concurrency:"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.preferredWidth: 56; text: modal.muxConcVal; onTextChanged: modal.muxConcVal = text
                                color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }
                        RowLayout {
                            spacing: 6
                            PmSwitch { checked: modal.fragmentVal; onToggled: modal.fragmentVal = checked }
                            Label { text: pm.isRu ? "TLS Fragment (от ТСПУ/DPI)" : "TLS Fragment (Anti-DPI)"; color: "#dcdce4"; font.pixelSize: 11 }
                        }
                        RowLayout {
                            spacing: 6
                            PmSwitch { checked: modal.tfoVal; onToggled: modal.tfoVal = checked }
                            Label { text: "TCP Fast Open"; color: "#dcdce4"; font.pixelSize: 11 }
                        }
                        RowLayout {
                            spacing: 6
                            Label { text: "KeepAlive (sec):"; color: "#9e9ea6"; font.pixelSize: 10 }
                            TextField {
                                Layout.preferredWidth: 56; text: modal.keepAliveVal; onTextChanged: modal.keepAliveVal = text
                                color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                                background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            }
                        }
                    }

                    // Per-Node Routing Preset + Per-Node Rules
                    Rectangle {
                        Layout.fillWidth: true; height: 1; color: "#272832"
                    }
                    Label {
                        text: pm.isRu ? "Пресет маршрутизации для этого узла" : "Per-Node Routing Preset"
                        color: "#ffffff"; font.pixelSize: 12; font.bold: true
                    }
                    Flow {
                        Layout.fillWidth: true; spacing: 6
                        Repeater {
                            model: pm.geodataHints.presets || [
                                { id: "default", name: pm.isRu ? "По умолчанию (глобальные)" : "Default (Global Rules)" },
                                { id: "ru-direct", name: pm.isRu ? "РФ напрямую + YouTube/AI в VPN" : "RU Direct + Streaming VPN" },
                                { id: "bypass-ads", name: pm.isRu ? "Без рекламы (AdBlock)" : "AdBlock Preset" },
                                { id: "global-vpn", name: pm.isRu ? "Весь трафик через этот узел" : "All Internet via Node" }
                            ]
                            delegate: Rectangle {
                                height: 26; radius: 4; implicitWidth: prL.implicitWidth + 14
                                color: modal.presetVal === modelData.id ? "#183324" : "#222329"
                                border.color: modal.presetVal === modelData.id ? "#1de966" : "#343640"
                                Label { id: prL; anchors.centerIn: parent; text: modelData.name; color: "#ffffff"; font.pixelSize: 10 }
                                MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: modal.presetVal = modelData.id }
                            }
                        }
                    }

                    RowLayout {
                        Layout.fillWidth: true; spacing: 8
                        PmSwitch { checked: modal.ignoreLanVal; onToggled: modal.ignoreLanVal = checked }
                        ColumnLayout {
                            Layout.fillWidth: true; spacing: 2
                            Label {
                                text: pm.isRu ? "Игнорировать правило LAN (Ignore LAN rule)" : "Ignore LAN rule"
                                color: "#ffffff"; font.pixelSize: 11; font.bold: true
                            }
                            Label {
                                Layout.fillWidth: true; wrapMode: Text.WordWrap
                                text: pm.isRu
                                    ? "Включайте только если знаете, зачем вам это нужно: принудительно направляет локальную сеть (LAN) через VPN-узел."
                                    : "Only enable if you know why you need this: forces private LAN traffic through this VPN node."
                                color: "#ff5c5c"; font.pixelSize: 10
                            }
                        }
                    }

                    RowLayout {
                        Layout.fillWidth: true; spacing: 8
                        Label { text: pm.isRu ? "Персональные правила узла:" : "Per-Node Rules:"; color: "#9e9ea6"; font.pixelSize: 11; Layout.fillWidth: true }
                        Rectangle {
                            height: 26; radius: 4; color: "#1c283a"; border.color: "#4e97fa"
                            implicitWidth: rbBtnL.implicitWidth + 14
                            Label { id: rbBtnL; anchors.centerIn: parent; text: pm.isRu ? "⚙ Конструктор" : "⚙ Rule Builder"; color: "#89b7ff"; font.pixelSize: 10; font.bold: true }
                            MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: modal.openRuleBuilder() }
                        }
                    }

                    RowLayout {
                        Layout.fillWidth: true; spacing: 6
                        TextField {
                            Layout.fillWidth: true; height: 30
                            text: modal.newRuleInput; onTextChanged: modal.newRuleInput = text
                            placeholderText: "- geoip:ru  /  + geosite:youtube  /  + srs:geosite-ru.srs  /  + example.com"
                            placeholderTextColor: "#60606a"; color: "#ffffff"; font.pixelSize: 11; font.family: "monospace"
                            background: Rectangle { color: "#121214"; radius: 4; border.color: "#2c2e38" }
                            onAccepted: { modal.appendNodeRule(modal.newRuleInput); modal.newRuleInput = "" }
                        }
                        Rectangle {
                            height: 30; radius: 4; color: "#4e97fa"; implicitWidth: addNRL.implicitWidth + 16
                            Label { id: addNRL; anchors.centerIn: parent; text: "+"; color: "#ffffff"; font.pixelSize: 13; font.bold: true }
                            MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: { modal.appendNodeRule(modal.newRuleInput); modal.newRuleInput = "" } }
                        }
                    }

                    Flow {
                        Layout.fillWidth: true; spacing: 5
                        Repeater {
                            model: modal.rulesList
                            delegate: Rectangle {
                                height: 24; radius: 4
                                color: modelData.trim().startsWith("+") ? "#122b1d" : "#2e1517"
                                border.color: modelData.trim().startsWith("+") ? "#1de966" : "#e01d1d"
                                implicitWidth: nrRow.implicitWidth + 14
                                RowLayout {
                                    id: nrRow; anchors.centerIn: parent; spacing: 6
                                    Label { text: modelData; color: "#ffffff"; font.pixelSize: 10; font.family: "monospace" }
                                    Label {
                                        text: "✕"; color: "#ff8888"; font.pixelSize: 10
                                        MouseArea {
                                            anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                            onClicked: {
                                                var next = modal.rulesList.slice(0)
                                                next.splice(index, 1)
                                                modal.rulesList = next
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            RowLayout {
                Layout.fillWidth: true; spacing: 10
                Item { Layout.fillWidth: true }
                Rectangle {
                    height: 32; radius: 4; color: "#25262e"; implicitWidth: cnLbl.implicitWidth + 20
                    Label { id: cnLbl; anchors.centerIn: parent; text: pm.isRu ? "Отмена" : "Cancel"; color: "#dcdce2"; font.pixelSize: 12 }
                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: pm.clearEditingNode() }
                }
                Rectangle {
                    height: 32; radius: 4; color: "#4e97fa"; implicitWidth: svLbl.implicitWidth + 24
                    Label { id: svLbl; anchors.centerIn: parent; text: pm.isRu ? "Сохранить изменения" : "Save Node"; color: "#ffffff"; font.pixelSize: 12; font.bold: true }
                    MouseArea {
                        anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                        onClicked: {
                            var p = parseInt(modal.portVal) || 443
                            var conc = parseInt(modal.muxConcVal)
                            if (isNaN(conc) || conc === 0) conc = 8
                            var ka = parseInt(modal.keepAliveVal) || 0
                            var wsh = parseInt(modal.wsHeartbeatVal) || 0
                            var alpnList = []
                            var parts = (modal.alpnVal || "").split(",")
                            for (var ai = 0; ai < parts.length; ai++) {
                                var item = parts[ai].trim()
                                if (item !== "") alpnList.push(item)
                            }
                            var wgAddrs = []
                            var waParts = (modal.wgAddrVal || "").split(",")
                            for (var wi = 0; wi < waParts.length; wi++) {
                                var wa = waParts[wi].trim()
                                if (wa !== "") wgAddrs.push(wa)
                            }
                            var wgDnsList = []
                            var wdParts = (modal.wgDnsVal || "").split(",")
                            for (var di = 0; di < wdParts.length; di++) {
                                var wd = wdParts[di].trim()
                                if (wd !== "") wgDnsList.push(wd)
                            }
                            var hdrObj = {}
                            if (modal.headersJsonVal.trim() !== "") {
                                try {
                                    var parsedHdr = JSON.parse(modal.headersJsonVal.trim())
                                    if (parsedHdr && typeof parsedHdr === "object" && !Array.isArray(parsedHdr)) {
                                        hdrObj = parsedHdr
                                    }
                                } catch (e) {}
                            }
                            var body = {
                                "name": modal.nameVal,
                                "protocol": modal.protoVal,
                                "address": modal.addrVal,
                                "port": p,
                                "method": modal.methodVal.trim(),
                                "encryption": modal.encVal.trim(),
                                "security": modal.secVal,
                                "network": modal.netVal,
                                "sni": modal.sniVal.trim(),
                                "host": modal.hostVal.trim(),
                                "path": modal.pathVal.trim(),
                                "flow": modal.flowVal.trim(),
                                "serviceName": modal.svcVal.trim(),
                                "headerType": modal.hdrTypeVal,
                                "xhttpMode": modal.xhttpModeVal,
                                "xhttpExtra": modal.xhttpExtraVal.trim(),
                                "grpcMultiMode": modal.grpcMultiVal,
                                "grpcAuthority": modal.grpcAuthVal.trim(),
                                "kcpSeed": modal.kcpSeedVal.trim(),
                                "wsHeartbeatPeriod": wsh,
                                "fingerprint": modal.fpVal.trim(),
                                "alpn": alpnList,
                                "headers": hdrObj,
                                "plugin": modal.pluginVal.trim(),
                                "pluginOpts": modal.pluginOptsVal.trim(),
                                "hyObfs": modal.hyObfsVal,
                                "hyObfsPassword": modal.hyObfsPassVal.trim(),
                                "hyPin": modal.hyPinVal.trim(),
                                "hyMport": modal.hyMportVal.trim(),
                                "wgPublicKey": modal.wgPubVal.trim(),
                                "wgPreSharedKey": modal.wgPskVal.trim(),
                                "wgAddresses": wgAddrs,
                                "wgDns": wgDnsList,
                                "wgMtu": parseInt(modal.wgMtuVal) || 1420,
                                "wgKeepAlive": parseInt(modal.wgKeepAliveVal) || 0,
                                "wgJc": parseInt(modal.wgJcVal) || 0,
                                "wgJmin": parseInt(modal.wgJminVal) || 0,
                                "wgJmax": parseInt(modal.wgJmaxVal) || 0,
                                "wgS1": parseInt(modal.wgS1Val) || 0,
                                "wgS2": parseInt(modal.wgS2Val) || 0,
                                "wgS3": parseInt(modal.wgS3Val) || 0,
                                "wgS4": parseInt(modal.wgS4Val) || 0,
                                "wgH1": modal.wgH1Val.trim(),
                                "wgH2": modal.wgH2Val.trim(),
                                "wgH3": modal.wgH3Val.trim(),
                                "wgH4": modal.wgH4Val.trim(),
                                "wgI1": modal.wgI1Val.trim(),
                                "wgI2": modal.wgI2Val.trim(),
                                "wgI3": modal.wgI3Val.trim(),
                                "wgI4": modal.wgI4Val.trim(),
                                "wgI5": modal.wgI5Val.trim(),
                                "realityPublicKey": modal.pbkVal.trim(),
                                "realityShortId": modal.sidVal.trim(),
                                "realitySpiderX": modal.spxVal.trim(),
                                "pinnedPeerCert": modal.pcsVal.trim(),
                                "verifyPeerCertByName": modal.vcnVal.trim(),
                                "echConfigList": modal.echVal.trim(),
                                "muxEnabled": modal.muxEnabledVal,
                                "muxConcurrency": conc,
                                "fragmentEnabled": modal.fragmentVal,
                                "tcpFastOpen": modal.tfoVal,
                                "tcpKeepAliveInterval": ka,
                                "rulePreset": modal.presetVal,
                                "ignoreLan": modal.ignoreLanVal,
                                "routingRules": modal.rulesList
                            }
                            if (modal.shareLinkVal.trim() !== "") {
                                body["shareLink"] = modal.shareLinkVal.trim()
                            }
                            if (modal.protoVal === "socks" || modal.protoVal === "http") {
                                if (modal.credVal.trim() !== "") body["credential"] = modal.credVal.trim()
                                if (modal.passVal.trim() !== "") body["password"] = modal.passVal.trim()
                            } else if (modal.credVal.trim() !== "") {
                                body["credential"] = modal.credVal.trim()
                                body["password"] = modal.credVal.trim()
                            }
                            pm.saveNodeEdit(modal.nodeId, body)
                        }
                    }
                }
            }
        }
    }
}
