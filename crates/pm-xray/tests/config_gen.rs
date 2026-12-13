//! Config generator tests; structures are compared with the canonical
//! xray-rs examples (`config example socks-direct`, `vless-tls` and the
//! vmess/trojan/shadowsocks fixtures).

use pm_xray::config::{generate_config, generate_config_with_stats, write_config, InboundProtocol};
use pm_xray::{Protocol, XrayNode};

fn node(raw: &str) -> XrayNode {
    XrayNode {
        id: "node-1".into(),
        subscription_id: "sub-1".into(),
        name: "Test".into(),
        country_code: "DE".into(),
        country_name: "Germany".into(),
        latitude: None,
        longitude: None,
        protocol: Protocol::Unknown,
        address: String::new(),
        port: 0,
        raw_config: raw.into(),
        ..Default::default()
    }
}

#[test]
fn config_matches_socks_direct_and_vless_tls_examples() {
    let raw = "vless://00010203-0405-0607-0809-0a0b0c0d0e0f@vless.example.com:443?type=ws&security=tls&path=%2Fws#DE-VLESS-01";
    let config = generate_config(&node(raw), 1080, InboundProtocol::Socks).unwrap();

    // `config example socks-direct`: inbound shape.
    assert_eq!(config["inbounds"][0]["tag"], "socks-in");
    assert_eq!(config["inbounds"][0]["protocol"], "socks");
    assert_eq!(config["inbounds"][0]["listen"], "127.0.0.1");
    assert_eq!(config["inbounds"][0]["port"], 1080);
    assert_eq!(config["inbounds"][0]["settings"]["auth"], "noauth");
    assert_eq!(config["inbounds"][0]["settings"]["udp"], true);

    // `config example vless-tls`: outbound + stream shape.
    let outbound = &config["outbounds"][0];
    assert_eq!(outbound["tag"], "proxy");
    assert_eq!(outbound["protocol"], "vless");
    assert_eq!(
        outbound["settings"]["vnext"][0]["address"],
        "vless.example.com"
    );
    assert_eq!(outbound["settings"]["vnext"][0]["port"], 443);
    assert_eq!(
        outbound["settings"]["vnext"][0]["users"][0]["id"],
        "00010203-0405-0607-0809-0a0b0c0d0e0f"
    );
    assert_eq!(outbound["settings"]["vnext"][0]["users"][0]["encryption"], "none");
    assert_eq!(outbound["streamSettings"]["network"], "ws");
    assert_eq!(outbound["streamSettings"]["security"], "tls");
    assert_eq!(
        outbound["streamSettings"]["tlsSettings"]["serverName"],
        "vless.example.com"
    );
    assert_eq!(outbound["streamSettings"]["wsSettings"]["path"], "/ws");
    assert_eq!(config["routing"]["domainStrategy"], "AsIs");
    assert_eq!(config["routing"]["rules"].as_array().unwrap().len(), 0);
}

#[test]
fn config_matches_protocol_fixtures() {
    // Flattened VMess settings, as in xray-rs tests/fixtures/configs/vmess.json.
    let raw = "vmess://00112233-4455-6677-8899-aabbccddeeff@vm.example:443";
    let config = generate_config(&node(raw), 1080, InboundProtocol::Socks).unwrap();
    let outbound = &config["outbounds"][0];
    assert_eq!(outbound["protocol"], "vmess");
    assert_eq!(outbound["settings"]["address"], "vm.example");
    assert_eq!(outbound["settings"]["id"], "00112233-4455-6677-8899-aabbccddeeff");
    assert_eq!(outbound["settings"]["security"], "auto");

    // Trojan with TLS, as in the trojan fixture.
    let raw = "trojan://synthetic-secret@trojan.example:443";
    let config = generate_config(&node(raw), 1080, InboundProtocol::Socks).unwrap();
    let outbound = &config["outbounds"][0];
    assert_eq!(outbound["protocol"], "trojan");
    assert_eq!(outbound["settings"]["password"], "synthetic-secret");
    assert_eq!(outbound["streamSettings"]["security"], "tls");
    assert_eq!(
        outbound["streamSettings"]["tlsSettings"]["serverName"],
        "trojan.example"
    );

    // Shadowsocks, as in the shadowsocks2022 fixture (method/password flat).
    let raw = "ss://YWVzLTEyOC1nY206cGFzc3dvcmQ@ss.example:8388";
    let config = generate_config(&node(raw), 1080, InboundProtocol::Socks).unwrap();
    let outbound = &config["outbounds"][0];
    assert_eq!(outbound["protocol"], "shadowsocks");
    assert_eq!(outbound["settings"]["method"], "aes-128-gcm");
    assert_eq!(outbound["settings"]["password"], "password");
}

#[test]
fn config_exposes_stats_api_when_port_is_set() {
    let raw = "vless://00010203-0405-0607-0809-0a0b0c0d0e0f@vless.example.com:443";
    let config = generate_config_with_stats(&node(raw), 1080, InboundProtocol::Socks, 62789)
        .unwrap();
    assert_eq!(config["api"]["tag"], "api");
    assert_eq!(config["api"]["services"][0], "StatsService");
    assert_eq!(config["stats"], serde_json::json!({}));
    assert_eq!(config["policy"]["system"]["statsOutboundUplink"], true);
    assert_eq!(config["policy"]["system"]["statsOutboundDownlink"], true);
    let inbounds = config["inbounds"].as_array().unwrap();
    assert_eq!(inbounds.len(), 2);
    assert_eq!(inbounds[1]["tag"], "api");
    assert_eq!(inbounds[1]["port"], 62789);
    assert_eq!(inbounds[1]["protocol"], "tunnel");

    let plain = generate_config(&node(raw), 1080, InboundProtocol::Socks).unwrap();
    assert!(plain.get("api").is_none());
    assert_eq!(plain["inbounds"].as_array().unwrap().len(), 1);
}

#[test]
fn config_supports_http_inbound_and_writes_to_disk() {
    let raw = "https://user:pass@proxy.example:443";
    let config = generate_config(&node(raw), 2080, InboundProtocol::Http).unwrap();
    assert_eq!(config["inbounds"][0]["protocol"], "http");
    assert_eq!(config["inbounds"][0]["port"], 2080);
    assert_eq!(config["outbounds"][0]["protocol"], "http");
    assert_eq!(config["outbounds"][0]["settings"]["user"], "user");
    assert_eq!(config["outbounds"][0]["settings"]["pass"], "pass");
    assert_eq!(config["outbounds"][0]["streamSettings"]["security"], "tls");

    let dir = std::env::temp_dir().join(format!("pm-xray-config-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = write_config(&dir, &node(raw), 2080, InboundProtocol::Http).unwrap();
    assert!(path.exists());
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(written, config);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn config_generates_reality_settings_with_public_key() {
    let raw = "vless://3a17ce52-4547-45aa-9820-a7d03ad5faca@real.embrofree.org:443?encryption=none&type=tcp&security=reality&sni=cdn.jsdelivr.net&fp=firefox&pbk=wfp4jyEksrozyS739zqIsNXySoqeEVtaQlVmeNeLp28&sid=1234abcd#RealityNode";
    let config = generate_config(&node(raw), 10808, InboundProtocol::Socks).unwrap();

    let outbound = &config["outbounds"][0];
    assert_eq!(outbound["streamSettings"]["security"], "reality");
    assert!(outbound["streamSettings"].get("tlsSettings").is_none());
    let reality = &outbound["streamSettings"]["realitySettings"];
    assert_eq!(reality["show"], false);
    assert_eq!(reality["serverName"], "cdn.jsdelivr.net");
    assert_eq!(reality["fingerprint"], "firefox");
    assert_eq!(reality["publicKey"], "wfp4jyEksrozyS739zqIsNXySoqeEVtaQlVmeNeLp28");
    assert_eq!(reality["shortId"], "1234abcd");
}

#[test]
fn config_generates_xhttp_kcp_mux_and_fragment_options() {
    let raw = "vless://00010203-0405-0607-0809-0a0b0c0d0e0f@xh.example.com:443?type=xhttp&security=tls&sni=xh.example.com&host=cdn.example.com&path=%2Fxh&mode=packet-up&extra=%7B%22scMaxEachPostBytes%22%3A1000000%7D&mux=1&muxConcurrency=12&frag=1&tfo=1&keepalive=15#XHTTP";
    let config = generate_config(&node(raw), 1080, InboundProtocol::Socks).unwrap();
    let outbound = &config["outbounds"][0];
    assert_eq!(outbound["streamSettings"]["network"], "xhttp");
    assert_eq!(outbound["streamSettings"]["xhttpSettings"]["mode"], "packet-up");
    assert_eq!(outbound["streamSettings"]["xhttpSettings"]["scMaxEachPostBytes"], 1000000);
    assert_eq!(outbound["streamSettings"]["sockopt"]["dialerProxy"], "frag");
    assert_eq!(outbound["streamSettings"]["sockopt"]["tcpFastOpen"], true);
    assert_eq!(outbound["streamSettings"]["sockopt"]["tcpKeepAliveInterval"], 15);
    assert_eq!(outbound["mux"]["enabled"], true);
    assert_eq!(outbound["mux"]["concurrency"], 12);
    assert_eq!(config["outbounds"][1]["tag"], "frag");
    assert_eq!(config["outbounds"][1]["settings"]["fragment"]["packets"], "tlshello");

    let kcp_raw = "vless://00010203-0405-0607-0809-0a0b0c0d0e0f@kcp.example.com:4000?type=kcp&headerType=wechat-video&seed=myseed#KCP";
    let kcp_cfg = generate_config(&node(kcp_raw), 1080, InboundProtocol::Socks).unwrap();
    assert_eq!(kcp_cfg["outbounds"][0]["streamSettings"]["kcpSettings"]["header"]["type"], "wechat-video");
    assert_eq!(kcp_cfg["outbounds"][0]["streamSettings"]["kcpSettings"]["seed"], "myseed");
}

#[test]
fn vmess_sni_cipher_and_hysteria2_roundtrip() {
    use base64::Engine as _;
    let vmess_json = serde_json::json!({
        "v": "2",
        "ps": "VMess-Test",
        "add": "203.0.113.10",
        "port": "443",
        "id": "11111111-1111-4111-8111-111111111111",
        "scy": "chacha20-poly1305",
        "net": "ws",
        "host": "cdn.example.com",
        "path": "/ws",
        "tls": "tls",
        "sni": "sni.example.com"
    });
    let link = format!(
        "vmess://{}",
        base64::engine::general_purpose::STANDARD.encode(vmess_json.to_string().as_bytes())
    );
    let parsed = pm_xray::parser::parse_link(&link).unwrap();
    assert_eq!(parsed.sni, "sni.example.com");
    assert_eq!(parsed.method, "chacha20-poly1305");
    assert_eq!(parsed.security, "tls");
    let cfg = generate_config(&node(&link), 1080, InboundProtocol::Socks).unwrap();
    assert_eq!(cfg["outbounds"][0]["settings"]["security"], "chacha20-poly1305");
    assert_eq!(cfg["outbounds"][0]["streamSettings"]["tlsSettings"]["serverName"], "sni.example.com");

    let hy = "hysteria2://secret@203.0.113.20:20000-20010?sni=hy.example.com&pinSHA256=deadbeef&obfs=salamander&obfs-password=pass1234#HY2";
    let parsed_hy = pm_xray::parser::parse_link(hy).unwrap();
    let encoded_hy = pm_xray::parser::encode_share_link(&parsed_hy);
    let reparsed_hy = pm_xray::parser::parse_link(&encoded_hy).unwrap();
    assert_eq!(reparsed_hy.hy_pin, "deadbeef");
    assert_eq!(reparsed_hy.hy_mport, "20000-20010");
    assert_eq!(reparsed_hy.hy_obfs, "salamander");
}

#[test]
fn config_generates_amneziawg_and_plain_wg_junk_fields() {
    let awg_link = "awg://AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA%3D@198.51.100.10:51820?publickey=BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB%3D&address=10.8.0.2/32&jc=4&jmin=40&jmax=70&s1=15&s2=25&h1=1000-2000&h2=3000&h3=4000&h4=5000&i1=%3Cb%200xc0ffee%3E#AWG";
    let cfg = generate_config(&node(awg_link), 1080, InboundProtocol::Socks).unwrap();
    let proxy_out = cfg["outbounds"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["tag"] == "proxy")
        .unwrap();
    let settings = &proxy_out["settings"];
    assert_eq!(proxy_out["protocol"], "wireguard");
    assert_eq!(settings["jc"], 4);
    assert_eq!(settings["jmin"], 40);
    assert_eq!(settings["jmax"], 70);
    assert_eq!(settings["s1"], 15);
    assert_eq!(settings["s2"], 25);
    assert!(settings.get("s3").is_none());
    assert_eq!(settings["h1"], "1000-2000");
    assert_eq!(settings["h2"], "3000");
    assert_eq!(settings["i1"], "<b 0xc0ffee>");
    assert!(settings.get("i2").is_none());

    // Plain WG with junk omits S1..S4 and H1..H4 while keeping Jc/Jmin/Jmax.
    let wg_junk_link = "wg://AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA%3D@198.51.100.12:51820?publickey=BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB%3D&address=10.8.0.2/32&jc=4&jmin=40&jmax=70#WG-Junk";
    let junk_cfg = generate_config(&node(wg_junk_link), 1080, InboundProtocol::Socks).unwrap();
    let junk_proxy = junk_cfg["outbounds"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["tag"] == "proxy")
        .unwrap();
    let junk_settings = &junk_proxy["settings"];
    assert_eq!(junk_settings["jc"], 4);
    assert_eq!(junk_settings["jmin"], 40);
    assert_eq!(junk_settings["jmax"], 70);
    assert!(junk_settings.get("s1").is_none());
    assert!(junk_settings.get("h1").is_none());
    assert!(junk_settings.get("i1").is_none());
}

#[test]
fn config_generates_extra_app_nodes_with_rule_ordering_and_wg_dns() {
    use pm_xray::config::generate_config_with_extras;

    let mut primary = node("vless://00010203-0405-0607-0809-0a0b0c0d0e0f@vless.example.com:443#Main");
    primary.id = "main_node".into();

    let mut extra_trojan = node("trojan://secret@trojan.example.com:443#ExtraTrojan");
    extra_trojan.id = "app_trojan".into();

    let mut extra_wg = node("awg://AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA%3D@198.51.100.10:51820?publickey=BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB%3D&address=10.8.0.2/32&dns=9.9.9.9&jc=4&jmin=40&jmax=70#ExtraAWG");
    extra_wg.id = "app_awg".into();

    let custom_rules = vec![
        "- LAN".to_string(),
        "- geoip:ru".to_string(),
        "+ geosite:youtube".to_string(),
    ];

    let cfg = generate_config_with_extras(
        &primary,
        1080,
        InboundProtocol::Socks,
        62789,
        Some(&custom_rules),
        &[(&extra_trojan, 18081), (&extra_wg, 18082), (&primary, 18083)],
    )
    .unwrap();

    // Primary inbound + 2 extra inbounds + 1 stats api inbound (primary duplicate ignored)
    let inbounds = cfg["inbounds"].as_array().unwrap();
    assert_eq!(inbounds.len(), 4);
    assert_eq!(inbounds[1]["tag"], "in-node-app_trojan");
    assert_eq!(inbounds[1]["port"], 18081);
    assert_eq!(inbounds[2]["tag"], "in-node-app_awg");
    assert_eq!(inbounds[2]["port"], 18082);

    let outbounds = cfg["outbounds"].as_array().unwrap();
    assert!(outbounds.iter().any(|o| o["tag"] == "node-app_trojan" && o["protocol"] == "trojan"));
    assert!(outbounds.iter().any(|o| o["tag"] == "node-app_awg" && o["protocol"] == "wireguard"));

    // WireGuard in extras enables DNS and IPOnDemand.
    assert_eq!(cfg["dns"]["servers"][0], "9.9.9.9");
    assert_eq!(cfg["routing"]["domainStrategy"], "IPOnDemand");

    // Rule order: WG DNS (untagged) -> user rules in declared order (+ scoped per inbound) -> in-node-* fallback rules.
    let rules = cfg["routing"]["rules"].as_array().unwrap();
    assert_eq!(rules.len(), 8);
    assert!(rules[0].get("inboundTag").is_none());
    assert_eq!(rules[0]["outboundTag"], "node-app_awg");
    assert_eq!(rules[0]["ip"], serde_json::json!(["9.9.9.9"]));
    let rules = &rules[1..];
    assert_eq!(rules[0]["outboundTag"], "direct");
    assert_eq!(rules[1]["outboundTag"], "direct");
    assert_eq!(rules[2]["inboundTag"][0], "in-node-app_trojan");
    assert_eq!(rules[2]["outboundTag"], "node-app_trojan");
    assert_eq!(rules[3]["inboundTag"][0], "in-node-app_awg");
    assert_eq!(rules[3]["outboundTag"], "node-app_awg");
    assert_eq!(rules[4]["inboundTag"][0], "socks-in");
    assert_eq!(rules[4]["outboundTag"], "proxy");
    assert_eq!(rules[5]["inboundTag"][0], "in-node-app_trojan");
    assert_eq!(rules[5]["outboundTag"], "node-app_trojan");
    assert_eq!(rules[6]["inboundTag"][0], "in-node-app_awg");
    assert_eq!(rules[6]["outboundTag"], "node-app_awg");
}

#[test]
fn preserves_user_rule_order_for_proxy_before_direct() {
    use pm_xray::config::generate_config_with_extras;

    let mut primary = node("vless://00010203-0405-0607-0809-0a0b0c0d0e0f@vless.example.com:443#Main");
    primary.id = "main_node".into();

    let mut extra = node("trojan://secret@trojan.example.com:443#Extra");
    extra.id = "app_trojan".into();

    let custom_rules = vec![
        "+ gemini.google.com".to_string(),
        "- geosite:google".to_string(),
    ];

    let cfg_no_extras =
        generate_config_with_extras(&primary, 1080, InboundProtocol::Socks, 0, Some(&custom_rules), &[])
            .unwrap();
    let rules0 = cfg_no_extras["routing"]["rules"].as_array().unwrap();
    assert_eq!(rules0.len(), 2);
    assert_eq!(rules0[0]["domain"], serde_json::json!(["gemini.google.com"]));
    assert_eq!(rules0[0]["outboundTag"], "proxy");
    assert_eq!(rules0[1]["domain"], serde_json::json!(["geosite:google"]));
    assert_eq!(rules0[1]["outboundTag"], "direct");

    let cfg_with_extras = generate_config_with_extras(
        &primary,
        1080,
        InboundProtocol::Socks,
        0,
        Some(&custom_rules),
        &[(&extra, 18081)],
    )
    .unwrap();
    let rules1 = cfg_with_extras["routing"]["rules"].as_array().unwrap();
    assert_eq!(rules1.len(), 4);
    assert_eq!(rules1[0]["domain"], serde_json::json!(["gemini.google.com"]));
    assert_eq!(rules1[0]["inboundTag"], serde_json::json!(["in-node-app_trojan"]));
    assert_eq!(rules1[0]["outboundTag"], "node-app_trojan");
    assert_eq!(rules1[1]["domain"], serde_json::json!(["gemini.google.com"]));
    assert_eq!(rules1[1]["inboundTag"], serde_json::json!(["socks-in"]));
    assert_eq!(rules1[1]["outboundTag"], "proxy");
    assert_eq!(rules1[2]["domain"], serde_json::json!(["geosite:google"]));
    assert_eq!(rules1[2]["outboundTag"], "direct");
    assert_eq!(rules1[3]["inboundTag"], serde_json::json!(["in-node-app_trojan"]));
    assert_eq!(rules1[3]["outboundTag"], "node-app_trojan");
}
