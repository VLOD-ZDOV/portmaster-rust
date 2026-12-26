//! Generation of Xray JSON configuration for a selected node.
//!
//! The shape mirrors the canonical configurations shipped by xray-rs
//! (`config example socks-direct` / `vless-tls` and the vmess/trojan/
//! shadowsocks fixtures): a localhost SOCKS or HTTP inbound named
//! `socks-in`, a single `proxy` outbound and an empty `routing` section.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::model::{Protocol, XrayNode};
use crate::parser::{normalize_network, parse_link, ParsedProfile};
use crate::{Error, Result};

/// Turns parsed `headers` into the JSON object used by Xray stream settings.
/// `Host` is excluded: panels put it in the dedicated `host` field, and the
/// xray-rs parser rejects a duplicate Host header.
fn headers_value(headers: &[(String, String)]) -> Value {
    let mut object = Map::new();
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("host") {
            continue;
        }
        object.insert(name.clone(), json!(value));
    }
    Value::Object(object)
}

/// Default local SOCKS port.
pub const DEFAULT_INBOUND_PORT: u16 = 1080;
/// Default directory name for generated configs.
pub const CONFIG_DIR: &str = "xray";

/// Inbound protocol exposed to the rest of the system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboundProtocol {
    Socks,
    Http,
}

impl InboundProtocol {
    pub fn as_str(&self) -> &'static str {
        match self {
            InboundProtocol::Socks => "socks",
            InboundProtocol::Http => "http",
        }
    }
}

fn stream_settings(profile: &ParsedProfile) -> Value {
    let security = if profile.protocol == Protocol::Trojan && profile.security == "none" {
        // Trojan requires authenticated TLS; share links without an explicit
        // security parameter still mean TLS.
        "tls".to_string()
    } else {
        profile.security.clone()
    };
    let mut stream = Map::new();
    stream.insert("network".into(), json!(profile.network));
    stream.insert("security".into(), json!(security));

    if security == "reality" {
        let mut reality = Map::new();
        reality.insert("show".into(), json!(false));
        let server = if profile.sni.is_empty() {
            profile.address.clone()
        } else {
            profile.sni.clone()
        };
        reality.insert("serverName".into(), json!(server));
        if !profile.fingerprint.is_empty() {
            reality.insert("fingerprint".into(), json!(profile.fingerprint));
        }
        if !profile.reality_public_key.is_empty() {
            reality.insert("publicKey".into(), json!(profile.reality_public_key));
        }
        if !profile.reality_short_id.is_empty() {
            reality.insert("shortId".into(), json!(profile.reality_short_id));
        }
        if !profile.reality_spider_x.is_empty() {
            reality.insert("spiderX".into(), json!(profile.reality_spider_x));
        }
        stream.insert("realitySettings".into(), Value::Object(reality));
    } else if security == "tls" {
        let mut tls = Map::new();
        let server = if profile.sni.is_empty() {
            profile.address.clone()
        } else {
            profile.sni.clone()
        };
        tls.insert("serverName".into(), json!(server));
        if !profile.fingerprint.is_empty() {
            tls.insert("fingerprint".into(), json!(profile.fingerprint));
        }
        let alpn = if profile.protocol == Protocol::Hysteria2 {
            vec!["h3".to_string()]
        } else if profile.protocol == Protocol::Tuic && profile.alpn.is_empty() {
            vec!["h3".to_string()]
        } else {
            profile.alpn.clone()
        };
        if !alpn.is_empty() {
            tls.insert("alpn".into(), json!(alpn));
        }
        if profile.allow_insecure && matches!(profile.protocol, Protocol::Tuic | Protocol::AnyTls) {
            tls.insert("allowInsecure".into(), json!(true));
        }
        if !profile.hy_pin.is_empty() {
            tls.insert("pinnedPeerCertSha256".into(), json!(profile.hy_pin));
        } else if !profile.pinned_peer_cert.is_empty() {
            tls.insert("pinnedPeerCertSha256".into(), json!(profile.pinned_peer_cert));
        }
        if !profile.verify_peer_cert_by_name.is_empty() {
            tls.insert("verifyPeerCertByName".into(), json!(profile.verify_peer_cert_by_name));
        }
        if !profile.ech_config_list.is_empty() {
            tls.insert("echConfigList".into(), json!(profile.ech_config_list));
        }
        stream.insert("tlsSettings".into(), Value::Object(tls));
    }

    match normalize_network(&profile.network).as_str() {
        "ws" => {
            let mut ws = Map::new();
            if !profile.path.is_empty() {
                ws.insert("path".into(), json!(profile.path));
            }
            if !profile.host.is_empty() {
                ws.insert("host".into(), json!(profile.host));
            }
            if !profile.headers.is_empty() {
                ws.insert("headers".into(), headers_value(&profile.headers));
            }
            if profile.ws_heartbeat_period > 0 {
                ws.insert("heartbeatPeriod".into(), json!(profile.ws_heartbeat_period));
            }
            stream.insert("wsSettings".into(), Value::Object(ws));
        }
        "grpc" => {
            let mut grpc = Map::new();
            let service = if profile.service_name.is_empty() {
                &profile.path
            } else {
                &profile.service_name
            };
            if !service.is_empty() {
                grpc.insert("serviceName".into(), json!(service));
            }
            if !profile.grpc_authority.is_empty() {
                grpc.insert("authority".into(), json!(profile.grpc_authority));
            }
            if profile.grpc_multi_mode {
                grpc.insert("multiMode".into(), json!(true));
            }
            stream.insert("grpcSettings".into(), Value::Object(grpc));
        }
        "httpupgrade" => {
            let mut settings = Map::new();
            if !profile.path.is_empty() {
                settings.insert("path".into(), json!(profile.path));
            }
            if !profile.host.is_empty() {
                settings.insert("host".into(), json!(profile.host));
            }
            if !profile.headers.is_empty() {
                settings.insert("headers".into(), headers_value(&profile.headers));
            }
            stream.insert("httpupgradeSettings".into(), Value::Object(settings));
        }
        "xhttp" => {
            let mut xhttp = Map::new();
            if !profile.path.is_empty() {
                xhttp.insert("path".into(), json!(profile.path));
            }
            if !profile.host.is_empty() {
                xhttp.insert("host".into(), json!(profile.host));
            }
            if !profile.xhttp_mode.is_empty() {
                xhttp.insert("mode".into(), json!(profile.xhttp_mode));
            }
            if !profile.headers.is_empty() {
                xhttp.insert("headers".into(), headers_value(&profile.headers));
            }
            if !profile.xhttp_extra.is_empty() {
                if let Ok(Value::Object(extra_map)) = serde_json::from_str::<Value>(&profile.xhttp_extra) {
                    for (k, v) in extra_map {
                        xhttp.insert(k, v);
                    }
                }
            }
            stream.insert("xhttpSettings".into(), Value::Object(xhttp));
        }
        "kcp" => {
            let mut kcp = Map::new();
            let htype = if profile.header_type.is_empty() { "none" } else { profile.header_type.as_str() };
            kcp.insert("header".into(), json!({ "type": htype }));
            if !profile.kcp_seed.is_empty() {
                kcp.insert("seed".into(), json!(profile.kcp_seed));
            }
            stream.insert("kcpSettings".into(), Value::Object(kcp));
        }
        "raw" => {
            // xray-rs accepts only an absent/`none` RAW header type. Other
            // values are parsed but dropped, so the generated config stays
            // valid instead of failing on a panel-specific header type.
            if profile.header_type.eq_ignore_ascii_case("none") {
                let mut raw = Map::new();
                raw.insert("header".into(), json!({ "type": "none" }));
                stream.insert("rawSettings".into(), Value::Object(raw));
            }
        }
        _ => {}
    }

    if profile.fragment_enabled || profile.tcp_fast_open || profile.tcp_keep_alive_interval > 0 {
        let mut sockopt = Map::new();
        if profile.tcp_fast_open {
            sockopt.insert("tcpFastOpen".into(), json!(true));
        }
        if profile.tcp_keep_alive_interval > 0 {
            sockopt.insert("tcpKeepAliveInterval".into(), json!(profile.tcp_keep_alive_interval));
        }
        if profile.fragment_enabled && profile.protocol != Protocol::Wireguard {
            sockopt.insert("dialerProxy".into(), json!("frag"));
        }
        stream.insert("sockopt".into(), Value::Object(sockopt));
    }

    if profile.protocol == Protocol::Hysteria2 {
        let mut hysteria = Map::new();
        hysteria.insert("version".into(), json!(2));
        hysteria.insert("auth".into(), json!(profile.credential));
        stream.insert("hysteriaSettings".into(), Value::Object(hysteria));

        let mut udp = Vec::new();
        if profile.hy_obfs_password.len() >= 4 {
            let mut mask = json!({
                "type": "salamander",
                "settings": { "password": profile.hy_obfs_password },
            });
            if profile.hy_obfs.eq_ignore_ascii_case("gecko") {
                mask["settings"]["packetSize"] = json!("512-1200");
            }
            udp.push(mask);
        }
        if !profile.hy_mport.is_empty() {
            udp.push(json!({
                "type": "udphop",
                "settings": {
                    "mode": "intervalLocal,intervalRemote",
                    "remotePorts": profile.hy_mport,
                },
            }));
        }
        stream.insert("finalmask".into(), json!({ "udp": udp }));
    }
    Value::Object(stream)
}

fn outbound_settings(profile: &ParsedProfile) -> Result<Value> {
    let settings = match profile.protocol {
        Protocol::Vless => {
            let mut user = Map::new();
            user.insert("id".into(), json!(profile.credential));
            let encryption = if profile.encryption.is_empty() {
                "none"
            } else {
                &profile.encryption
            };
            user.insert("encryption".into(), json!(encryption));
            if !profile.flow.is_empty() {
                user.insert("flow".into(), json!(profile.flow));
            }
            let mut server = Map::new();
            server.insert("address".into(), json!(profile.address));
            server.insert("port".into(), json!(profile.port));
            server.insert("users".into(), json!(vec![Value::Object(user)]));
            json!({ "vnext": [Value::Object(server)] })
        }
        Protocol::Vmess => {
            let scy = if profile.method.is_empty() {
                "auto"
            } else {
                profile.method.as_str()
            };
            json!({
                "address": profile.address,
                "port": profile.port,
                "id": profile.credential,
                "security": scy,
            })
        }
        Protocol::Trojan => {
            // `flow` is parsed for completeness, but xray-rs (like Xray-core)
            // only accepts an empty Trojan flow, so it is not emitted here.
            json!({
                "address": profile.address,
                "port": profile.port,
                "password": profile.password,
            })
        }
        Protocol::Shadowsocks => {
            if profile.method.is_empty() || profile.password.is_empty() {
                return Err(Error::Config("Shadowsocks needs method and password".into()));
            }
            let mut settings = Map::new();
            settings.insert("address".into(), json!(profile.address));
            settings.insert("port".into(), json!(profile.port));
            settings.insert("method".into(), json!(profile.method));
            settings.insert("password".into(), json!(profile.password));
            if !profile.plugin.is_empty() {
                // xray-rs has no Shadowsocks plugin support (obfs-local,
                // v2ray-plugin, ...): these settings are rejected by
                // `reject_unknown_fields` and the config would not load at
                // all. Drop them so the node still connects, but warn that a
                // server requiring the plugin will likely carry no traffic.
                tracing::warn!(
                    plugin = %profile.plugin,
                    "xray: Shadowsocks obfs plugin is unsupported by xray-rs; connecting without it may fail"
                );
            }
            Value::Object(settings)
        }
        Protocol::Hysteria2 => {
            json!({
                "version": 2,
                "address": profile.address,
                "port": profile.port,
            })
        }
        Protocol::Tuic => {
            let mut settings = Map::new();
            settings.insert("address".into(), json!(profile.address));
            settings.insert("port".into(), json!(profile.port));
            settings.insert("uuid".into(), json!(profile.credential));
            settings.insert("password".into(), json!(profile.password));
            if !profile.tuic_udp_relay_mode.is_empty() {
                settings.insert("udpRelayMode".into(), json!(profile.tuic_udp_relay_mode));
            }
            Value::Object(settings)
        }
        Protocol::AnyTls => {
            json!({
                "address": profile.address,
                "port": profile.port,
                "password": profile.password,
            })
        }
        Protocol::Wireguard => {
            let wg = profile.wireguard.as_ref().ok_or_else(|| {
                Error::Config("WireGuard link has no decoded configuration".into())
            })?;
            let mut settings = Map::new();
            settings.insert("secretKey".into(), json!(wg.secret_key));
            settings.insert("address".into(), json!(wg.addresses));
            settings.insert("mtu".into(), json!(wg.mtu));
            settings.insert("remoteDNS".into(), json!(wg.dns));
            let mut peers = Vec::new();
            let mut peer = Map::new();
            peer.insert("publicKey".into(), json!(wg.public_key));
            peer.insert("endpoint".into(), json!(wg.endpoint));
            peer.insert("allowedIPs".into(), json!(wg.allowed_ips));
            peer.insert("keepAlive".into(), json!(wg.keep_alive));
            if !wg.pre_shared_key.is_empty() {
                peer.insert("preSharedKey".into(), json!(wg.pre_shared_key));
            }
            peers.push(Value::Object(peer));
            settings.insert("peers".into(), json!(peers));
            for (k, v) in [
                ("jc", wg.jc),
                ("jmin", wg.jmin),
                ("jmax", wg.jmax),
                ("s1", wg.s1),
                ("s2", wg.s2),
                ("s3", wg.s3),
                ("s4", wg.s4),
            ] {
                if v > 0 {
                    settings.insert(k.into(), json!(v));
                }
            }
            for (k, v) in [
                ("h1", &wg.h1),
                ("h2", &wg.h2),
                ("h3", &wg.h3),
                ("h4", &wg.h4),
                ("i1", &wg.i1),
                ("i2", &wg.i2),
                ("i3", &wg.i3),
                ("i4", &wg.i4),
                ("i5", &wg.i5),
            ] {
                if !v.is_empty() {
                    settings.insert(k.into(), json!(v));
                }
            }
            Value::Object(settings)
        }
        Protocol::Socks | Protocol::Http => {
            let mut settings = Map::new();
            settings.insert("address".into(), json!(profile.address));
            settings.insert("port".into(), json!(profile.port));
            if !profile.credential.is_empty() {
                settings.insert("user".into(), json!(profile.credential));
                settings.insert("pass".into(), json!(profile.password));
            }
            Value::Object(settings)
        }
        Protocol::Unknown => {
            return Err(Error::Config("cannot build config for unknown protocol".into()));
        }
    };
    Ok(settings)
}

/// Parses high-level routing rules (e.g. from `xray/rules` or `spn/usagePolicy`) into Xray field rules.
///
/// Supports:
/// - `+ geoip:ru` or `- geoip:ru` (route via VPN or direct bypass)
/// - `+ geosite:google` or `- geosite:google`
/// - `- geosite:category-ads-all` (blocked via blackhole)
/// - `- LAN` or `- Localhost` (routed to `geoip:private` direct)
/// - `+ 1.2.3.4/24` or `- 1.2.3.4/24`
/// - `+ domain.com` or `- domain.com`
pub fn parse_routing_rules(raw_rules: &[String]) -> Vec<Value> {
    let mut rules = Vec::new();
    for rule in raw_rules {
        let rule = rule.trim();
        if rule.is_empty() || rule.starts_with('#') {
            continue;
        }
        let (action, rest) = if let Some(stripped) = rule.strip_prefix('+') {
            ("proxy", stripped.trim_start())
        } else if let Some(stripped) = rule.strip_prefix('-') {
            ("direct", stripped.trim_start())
        } else {
            ("proxy", rule)
        };
        let target = rest.split_whitespace().next().unwrap_or("").trim();
        if target.is_empty() {
            continue;
        }
        if target.starts_with("srs:") || target.to_ascii_lowercase().ends_with(".srs") {
            let outbound_tag = if action == "direct" && target.to_ascii_lowercase().contains("ads") {
                "block"
            } else {
                action
            };
            rules.push(json!({
                "type": "field",
                "outboundTag": outbound_tag,
                "ruleSet": [target]
            }));
        } else if target.starts_with("geoip:") || target.contains('/') || target.parse::<std::net::IpAddr>().is_ok() {
            rules.push(json!({
                "type": "field",
                "outboundTag": action,
                "ip": [target]
            }));
        } else if target.eq_ignore_ascii_case("LAN") {
            rules.push(json!({
                "type": "field",
                "outboundTag": action,
                "ip": [
                    "192.168.0.0/16",
                    "10.0.0.0/8",
                    "172.16.0.0/12",
                    "169.254.0.0/16",
                    "100.64.0.0/10",
                    "fe80::/10",
                    "fc00::/7"
                ]
            }));
        } else if target.eq_ignore_ascii_case("Localhost") {
            rules.push(json!({
                "type": "field",
                "outboundTag": action,
                "ip": ["127.0.0.0/8", "::1/128"]
            }));
        } else if target.starts_with("geosite:") {
            let outbound_tag = if action == "direct" && target.contains("category-ads") {
                "block"
            } else {
                action
            };
            rules.push(json!({
                "type": "field",
                "outboundTag": outbound_tag,
                "domain": [target]
            }));
        } else {
            rules.push(json!({
                "type": "field",
                "outboundTag": action,
                "domain": [target]
            }));
        }
    }
    rules
}

/// Builds the full Xray JSON configuration for a node without a stats API.
pub fn generate_config(
    node: &XrayNode,
    inbound_port: u16,
    inbound: InboundProtocol,
) -> Result<Value> {
    generate_config_with_stats(node, inbound_port, inbound, 0)
}

/// Builds the full Xray JSON configuration for a node.
///
/// When `stats_port` is non-zero an `api` inbound with `StatsService` is
/// added, together with the `stats` section and outbound traffic policies,
/// so the gRPC StatsService client has a server to talk to.
pub fn generate_config_with_stats(
    node: &XrayNode,
    inbound_port: u16,
    inbound: InboundProtocol,
    stats_port: u16,
) -> Result<Value> {
    generate_config_full(node, inbound_port, inbound, stats_port, None)
}

fn build_outbound_for_profile(profile: &ParsedProfile, tag: &str) -> Result<(Value, bool)> {
    if profile.address.is_empty() || profile.port == 0 {
        return Err(Error::Config("node has no usable server address".into()));
    }
    if profile.security == "reality" && profile.reality_public_key.is_empty() {
        return Err(Error::Config(
            "reality profile is missing required reality publicKey (pbk)".into(),
        ));
    }
    let is_wireguard = profile.protocol == Protocol::Wireguard;
    let mut outbound = Map::new();
    outbound.insert("tag".into(), json!(tag));
    outbound.insert("protocol".into(), json!(profile.protocol.as_str()));
    outbound.insert("settings".into(), outbound_settings(profile)?);
    // WireGuard takes no stream settings (xray-rs accepts only sockopt and
    // finalmask there, and this generator needs neither).
    if !is_wireguard {
        outbound.insert("streamSettings".into(), stream_settings(profile));
        if profile.mux_enabled {
            let conc = if profile.mux_concurrency > 0 {
                profile.mux_concurrency
            } else {
                8
            };
            outbound.insert(
                "mux".into(),
                json!({
                    "enabled": true,
                    "concurrency": conc,
                    "xudpConcurrency": 16,
                    "xudpProxyUDP443": "reject",
                }),
            );
        }
    }
    Ok((
        Value::Object(outbound),
        !is_wireguard && profile.fragment_enabled,
    ))
}

fn build_inbound(tag: &str, inbound: InboundProtocol, port: u16) -> Value {
    let inbound_settings = match inbound {
        InboundProtocol::Socks => json!({ "auth": "noauth", "udp": true }),
        InboundProtocol::Http => json!({ "auth": "noauth" }),
    };
    json!({
        "tag": tag,
        "protocol": inbound.as_str(),
        "listen": "127.0.0.1",
        "port": port,
        "settings": inbound_settings,
        "sniffing": {
            "enabled": true,
            "destOverride": ["http", "tls", "quic"],
            "routeOnly": true
        }
    })
}

fn is_catch_all_cidr(s: &str) -> bool {
    let t = s.trim();
    t == "0.0.0.0/0" || t == "::/0"
}

fn specific_wg_ips(allowed_ips: &[String]) -> Vec<String> {
    allowed_ips
        .iter()
        .filter(|cidr| !is_catch_all_cidr(cidr))
        .cloned()
        .collect()
}

fn wg_dns_servers(profile: &ParsedProfile) -> Vec<String> {
    let wg = profile.wireguard.as_ref().expect("wireguard profile");
    if wg.dns.is_empty() {
        let has_v6 = wg.addresses.iter().any(|a| a.contains(':'));
        if has_v6 {
            ["1.1.1.1", "1.0.0.1", "2606:4700:4700::1111", "2606:4700:4700::1001"]
                .iter()
                .map(|ip| (*ip).to_string())
                .collect()
        } else {
            ["1.1.1.1", "1.0.0.1"]
                .iter()
                .map(|ip| (*ip).to_string())
                .collect()
        }
    } else {
        wg.dns.clone()
    }
}

/// Builds the full Xray JSON configuration for a node including optional custom routing rules.
pub fn generate_config_full(
    node: &XrayNode,
    inbound_port: u16,
    inbound: InboundProtocol,
    stats_port: u16,
    rules: Option<&[String]>,
) -> Result<Value> {
    generate_config_with_extras(node, inbound_port, inbound, stats_port, rules, &[])
}

/// Builds the full Xray JSON configuration for a primary node plus additional per-app nodes.
pub fn generate_config_with_extras(
    node: &XrayNode,
    inbound_port: u16,
    inbound: InboundProtocol,
    stats_port: u16,
    rules: Option<&[String]>,
    extra_nodes: &[(&XrayNode, u16)],
) -> Result<Value> {
    if inbound_port == 0 {
        return Err(Error::Config("inbound port must not be zero".into()));
    }
    let profile = parse_link(&node.raw_config)?;
    let (primary_outbound, primary_fragment) = build_outbound_for_profile(&profile, "proxy")?;
    let is_wireguard = profile.protocol == Protocol::Wireguard;
    let mut any_wireguard = is_wireguard;
    let mut any_fragment = primary_fragment;
    let mut dns_servers = if is_wireguard {
        Some(wg_dns_servers(&profile))
    } else {
        None
    };

    let mut inbounds = vec![build_inbound("socks-in", inbound, inbound_port)];
    let mut extra_outbounds = Vec::new();
    let mut extra_rules = Vec::new();
    let mut extra_node_tags: Vec<(String, String)> = Vec::new();
    // WireGuard DNS servers (often private peer IPs) must route into the tunnel
    // BEFORE `- LAN` (geoip:private) even for Xray's own internal DNS queries
    // which carry no `inboundTag`. Non-catch-all AllowedIPs (e.g. remote LAN
    // subnets, excluding 0.0.0.0/0 and ::/0) also precede `- LAN`.
    let mut wg_dns_rules = Vec::new();
    let mut wg_priority_rules = Vec::new();
    if let Some(wg) = profile.wireguard.as_ref().filter(|_| is_wireguard) {
        if let Some(ref servers) = dns_servers {
            if !servers.is_empty() {
                wg_dns_rules.push(json!({
                    "type": "field",
                    "ip": servers,
                    "outboundTag": "proxy",
                }));
            }
        }
        let specific = specific_wg_ips(&wg.allowed_ips);
        if !specific.is_empty() {
            wg_priority_rules.push(json!({
                "type": "field",
                "inboundTag": ["socks-in"],
                "ip": specific,
                "outboundTag": "proxy",
            }));
        }
    }
    let mut seen_ids = HashSet::new();
    if !node.id.is_empty() {
        seen_ids.insert(node.id.as_str());
    }
    let mut used_ports = HashSet::from([inbound_port]);
    if stats_port != 0 {
        used_ports.insert(stats_port);
    }

    for &(extra_node, port) in extra_nodes {
        if extra_node.id.is_empty()
            || !is_safe_node_id(&extra_node.id)
            || port == 0
            || !used_ports.insert(port)
            || !seen_ids.insert(extra_node.id.as_str())
        {
            continue;
        }
        let extra_profile = parse_link(&extra_node.raw_config)?;
        let out_tag = format!("node-{}", extra_node.id);
        let in_tag = format!("in-node-{}", extra_node.id);
        let (extra_outbound, extra_fragment) =
            build_outbound_for_profile(&extra_profile, &out_tag)?;
        any_fragment |= extra_fragment;
        if extra_profile.protocol == Protocol::Wireguard {
            any_wireguard = true;
            let extra_dns = wg_dns_servers(&extra_profile);
            if !extra_dns.is_empty() {
                wg_dns_rules.push(json!({
                    "type": "field",
                    "ip": extra_dns,
                    "outboundTag": out_tag.clone(),
                }));
            }
            if let Some(wg) = extra_profile.wireguard.as_ref() {
                let specific = specific_wg_ips(&wg.allowed_ips);
                if !specific.is_empty() {
                    wg_priority_rules.push(json!({
                        "type": "field",
                        "inboundTag": [in_tag.clone()],
                        "ip": specific,
                        "outboundTag": out_tag.clone(),
                    }));
                }
            }
            if dns_servers.is_none() {
                dns_servers = Some(extra_dns);
            }
        }
        if extra_node.ignore_lan {
            wg_priority_rules.push(json!({
                "type": "field",
                "inboundTag": [in_tag.clone()],
                "outboundTag": out_tag.clone(),
            }));
        }
        inbounds.push(build_inbound(&in_tag, inbound, port));
        extra_outbounds.push(extra_outbound);
        extra_node_tags.push((in_tag.clone(), out_tag.clone()));
        extra_rules.push(json!({
            "type": "field",
            "inboundTag": [in_tag],
            "outboundTag": out_tag,
        }));
    }

    let mut outbounds = Vec::new();
    if is_wireguard {
        outbounds.push(json!({ "tag": "direct", "protocol": "freedom", "settings": {} }));
        outbounds.push(primary_outbound);
        outbounds.extend(extra_outbounds);
        if any_fragment {
            outbounds.push(json!({
                "tag": "frag",
                "protocol": "freedom",
                "settings": {
                    "fragment": {
                        "packets": "tlshello",
                        "length": "100-200",
                        "interval": "10-20",
                    }
                }
            }));
        }
    } else {
        outbounds.push(primary_outbound);
        outbounds.extend(extra_outbounds);
        if any_fragment {
            outbounds.push(json!({
                "tag": "frag",
                "protocol": "freedom",
                "settings": {
                    "fragment": {
                        "packets": "tlshello",
                        "length": "100-200",
                        "interval": "10-20",
                    }
                }
            }));
        }
        outbounds.push(json!({ "tag": "direct", "protocol": "freedom", "settings": {} }));
    }
    outbounds.push(json!({ "tag": "block", "protocol": "blackhole", "settings": {} }));

    let mut config = json!({
        "inbounds": inbounds,
        "outbounds": outbounds,
        "routing": {
            "domainStrategy": "AsIs",
            "rules": [],
        },
    });

    let mut routing_rules = wg_dns_rules;
    routing_rules.extend(wg_priority_rules);
    if let Some(custom) = rules {
        for mut rule in parse_routing_rules(custom) {
            let is_proxy = rule
                .get("outboundTag")
                .and_then(Value::as_str)
                == Some("proxy");
            if is_proxy && !extra_node_tags.is_empty() {
                // Scope `+` rules by inboundTag so per-app nodes keep their
                // dedicated outbound while still respecting user rule order
                // (e.g. `+ exception` before `- wildcard`).
                for (in_tag, out_tag) in &extra_node_tags {
                    let mut cloned = rule.clone();
                    if let Some(obj) = cloned.as_object_mut() {
                        obj.insert("inboundTag".into(), json!([in_tag]));
                        obj.insert("outboundTag".into(), json!(out_tag));
                    }
                    routing_rules.push(cloned);
                }
                if let Some(obj) = rule.as_object_mut() {
                    obj.insert("inboundTag".into(), json!(["socks-in"]));
                }
            }
            routing_rules.push(rule);
        }
    }
    routing_rules.extend(extra_rules);

    if is_wireguard {
        let wg = profile.wireguard.as_ref().expect("checked above");
        let servers = dns_servers.clone().unwrap_or_else(|| wg_dns_servers(&profile));
        let mut routed = wg.allowed_ips.clone();
        routed.extend(servers.iter().cloned());
        routing_rules.push(json!({ "type": "field", "ip": routed, "outboundTag": "proxy" }));
    }
    if any_wireguard {
        if let Some(servers) = dns_servers {
            config["dns"] = json!({ "servers": servers });
        }
    }

    let domain_strategy = if routing_rules.is_empty() {
        "AsIs"
    } else if any_wireguard {
        "IPOnDemand"
    } else {
        "IPIfNonMatch"
    };

    config["routing"] = json!({
        "domainStrategy": domain_strategy,
        "rules": routing_rules,
    });
    if stats_port != 0 {
        config["api"] = json!({
            "tag": "api",
            "services": ["StatsService"],
        });
        config["inbounds"].as_array_mut().expect("inbounds array").push(json!({
            "tag": "api",
            "listen": "127.0.0.1",
            "port": stats_port,
            "protocol": "tunnel",
            "settings": { "address": "127.0.0.1" },
        }));
        config["stats"] = json!({});
        config["policy"] = json!({
            "system": {
                "statsOutboundUplink": true,
                "statsOutboundDownlink": true,
            },
        });
    }
    Ok(config)
}

/// Writes a generated config into `data_dir/xray/xray-<node id>.json` and
/// returns its path.
pub fn write_config(
    data_dir: &Path,
    node: &XrayNode,
    inbound_port: u16,
    inbound: InboundProtocol,
) -> Result<PathBuf> {
    write_config_with_stats(data_dir, node, inbound_port, inbound, 0)
}

/// Returns true if a node ID can be safely embedded into a config filename (`xray-<id>.json`).
pub fn is_safe_node_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Writes a generated config with custom routing rules into `data_dir/xray/xray-<node id>.json`
pub fn write_config_full(
    data_dir: &Path,
    node: &XrayNode,
    inbound_port: u16,
    inbound: InboundProtocol,
    stats_port: u16,
    rules: Option<&[String]>,
) -> Result<PathBuf> {
    write_config_with_extras(data_dir, node, inbound_port, inbound, stats_port, rules, &[])
}

/// Writes a generated config with custom routing rules and extra per-app nodes into
/// `data_dir/xray/xray-<node id>.json`.
pub fn write_config_with_extras(
    data_dir: &Path,
    node: &XrayNode,
    inbound_port: u16,
    inbound: InboundProtocol,
    stats_port: u16,
    rules: Option<&[String]>,
    extra_nodes: &[(&XrayNode, u16)],
) -> Result<PathBuf> {
    if !is_safe_node_id(&node.id) {
        return Err(Error::Config(format!("invalid node id: {}", node.id)));
    }
    let directory = data_dir.join(CONFIG_DIR);
    std::fs::create_dir_all(&directory).map_err(|error| Error::Config(error.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))
            .map_err(|error| Error::Config(error.to_string()))?;
    }
    let has_geoip = directory.join("geoip.dat").is_file();
    let has_geosite = directory.join("geosite.dat").is_file();
    let path = directory.join(format!("xray-{}.json", node.id));
    let mut config = generate_config_with_extras(
        node,
        inbound_port,
        inbound,
        stats_port,
        rules,
        extra_nodes,
    )?;
    if !has_geoip || !has_geosite {
        if let Some(rule_arr) = config
            .get_mut("routing")
            .and_then(|r| r.get_mut("rules"))
            .and_then(Value::as_array_mut)
        {
            let before = rule_arr.len();
            rule_arr.retain(|rule| {
                let needs_geoip = rule
                    .get("ip")
                    .and_then(Value::as_array)
                    .is_some_and(|ips| {
                        ips.iter()
                            .any(|v| v.as_str().is_some_and(|s| s.starts_with("geoip:")))
                    });
                let needs_geosite = rule
                    .get("domain")
                    .and_then(Value::as_array)
                    .is_some_and(|ds| {
                        ds.iter()
                            .any(|v| v.as_str().is_some_and(|s| s.starts_with("geosite:")))
                    });
                (!needs_geoip || has_geoip) && (!needs_geosite || has_geosite)
            });
            if rule_arr.len() < before {
                tracing::warn!(
                    skipped = before - rule_arr.len(),
                    has_geoip,
                    has_geosite,
                    dir = %directory.display(),
                    "xray: skipped geoip:/geosite: rules because geoip.dat/geosite.dat is missing; download GeoIP/GeoSite data to enable them"
                );
            }
        }
    }
    let text = serde_json::to_string_pretty(&config).map_err(|error| Error::Config(error.to_string()))?;
    let tmp_path = directory.join(format!("config.json.tmp.{}", std::process::id()));
    let write_res: std::io::Result<()> = (|| {
        use std::io::Write;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp_path)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(error) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(Error::Config(error.to_string()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(error) = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600)) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(Error::Config(error.to_string()));
        }
    }
    if let Err(error) = std::fs::rename(&tmp_path, &path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(Error::Config(error.to_string()));
    }
    Ok(path)
}

/// Like [`write_config`], but includes the gRPC stats API inbound.
pub fn write_config_with_stats(
    data_dir: &Path,
    node: &XrayNode,
    inbound_port: u16,
    inbound: InboundProtocol,
    stats_port: u16,
) -> Result<PathBuf> {
    write_config_full(data_dir, node, inbound_port, inbound, stats_port, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Protocol;

    fn node(raw: &str) -> XrayNode {
        XrayNode {
            id: "test".into(),
            subscription_id: "sub".into(),
            name: "Test".into(),
            country_code: String::new(),
            country_name: String::new(),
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
    fn matches_xray_rs_socks_direct_example() {
        let config = generate_config(
            &node("vless://00010203-0405-0607-0809-0a0b0c0d0e0f@example.com:443"),
            1080,
            InboundProtocol::Socks,
        )
        .unwrap();
        assert_eq!(config["inbounds"][0]["tag"], "socks-in");
        assert_eq!(config["inbounds"][0]["protocol"], "socks");
        assert_eq!(config["inbounds"][0]["listen"], "127.0.0.1");
        assert_eq!(config["inbounds"][0]["port"], 1080);
        assert_eq!(config["inbounds"][0]["settings"]["auth"], "noauth");
        assert_eq!(config["inbounds"][0]["settings"]["udp"], true);
        assert_eq!(config["outbounds"][0]["protocol"], "vless");
        assert_eq!(
            config["outbounds"][0]["settings"]["vnext"][0]["users"][0]["id"],
            "00010203-0405-0607-0809-0a0b0c0d0e0f"
        );
        assert_eq!(config["routing"]["domainStrategy"], "AsIs");
        assert_eq!(config["routing"]["rules"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn builds_settings_for_every_protocol() {
        let cases = [
            "vmess://00112233-4455-6677-8899-aabbccddeeff@vm.example:443",
            "trojan://secret@tr.example:443",
            "ss://YWVzLTEyOC1nY206cGFzc3dvcmQ@ss.example:8388",
            "socks://user:pass@[2001:db8::7]:1080#Test",
            "https://user:pass@proxy.example:443",
        ];
        for raw in cases {
            let config = generate_config(&node(raw), 2080, InboundProtocol::Http).unwrap();
            let outbound = &config["outbounds"][0];
            assert!(!outbound["protocol"].as_str().unwrap().is_empty(), "{raw}");
            assert!(outbound["settings"].is_object(), "{raw}");
            assert_eq!(config["inbounds"][0]["protocol"], "http");
            assert_eq!(config["inbounds"][0]["port"], 2080);
        }
    }

    #[test]
    fn skips_geo_rules_when_dat_assets_missing() {
        let dir = std::env::temp_dir().join(format!("pm-xray-geotest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let xray_dir = dir.join(CONFIG_DIR);
        std::fs::create_dir_all(&xray_dir).unwrap();

        let test_node = node("vless://00010203-0405-0607-0809-0a0b0c0d0e0f@example.com:443");
        let rules = vec![
            "- LAN".to_string(),
            "- geoip:ru".to_string(),
            "+ geosite:youtube".to_string(),
            "+ .example.com".to_string(),
        ];

        // Without geoip.dat / geosite.dat, geoip:/geosite: rules are omitted so Xray can still start.
        let cfg_path = write_config_full(&dir, &test_node, 1080, InboundProtocol::Socks, 0, Some(&rules)).unwrap();
        let written: Value = serde_json::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
        assert_eq!(written["routing"]["rules"].as_array().unwrap().len(), 2);

        // Once geoip.dat and geosite.dat exist, all 4 rules are emitted.
        std::fs::write(xray_dir.join("geoip.dat"), b"dummy").unwrap();
        std::fs::write(xray_dir.join("geosite.dat"), b"dummy").unwrap();
        let cfg_path2 = write_config_full(&dir, &test_node, 1080, InboundProtocol::Socks, 0, Some(&rules)).unwrap();
        let written2: Value = serde_json::from_str(&std::fs::read_to_string(&cfg_path2).unwrap()).unwrap();
        assert_eq!(written2["routing"]["rules"].as_array().unwrap().len(), 4);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_path_traversal_node_id() {
        let dir = std::env::temp_dir().join(format!("pm-xray-traversal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for bad in ["../../etc/evil", "../a", "a/b", r"a\b", "", "node.json"] {
            let mut n = node("vless://00010203-0405-0607-0809-0a0b0c0d0e0f@example.com:443");
            n.id = bad.into();
            let err = write_config_full(&dir, &n, 1080, InboundProtocol::Socks, 0, None).unwrap_err();
            assert!(matches!(err, Error::Config(_)), "{bad}: {err}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wireguard_routing_preserves_direct_rules_and_protects_private_dns() {
        let ini = "[Interface]\nPrivateKey = AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\nAddress = 10.64.0.2/32\nDNS = 10.64.0.1\n\n[Peer]\nPublicKey = BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB=\nAllowedIPs = 0.0.0.0/0, ::/0\nEndpoint = 1.2.3.4:51820\n";
        let rules = vec![
            "- LAN".to_string(),
            "- ya.ru".to_string(),
            "+ .example.com".to_string(),
        ];
        let cfg = generate_config_full(&node(ini), 1080, InboundProtocol::Socks, 0, Some(&rules)).unwrap();
        let routing_rules = cfg["routing"]["rules"].as_array().unwrap();

        // Rule 0: private WG DNS server (10.64.0.1) without inboundTag so Xray internal DNS matches.
        assert_eq!(routing_rules[0]["ip"], json!(["10.64.0.1"]));
        assert_eq!(routing_rules[0]["outboundTag"], "proxy");
        assert!(routing_rules[0].get("inboundTag").is_none());

        // Catch-all 0.0.0.0/0 must NOT appear before `- LAN` / `- ya.ru`.
        let lan_pos = routing_rules
            .iter()
            .position(|r| {
                r["outboundTag"] == "direct"
                    && r["ip"].as_array().is_some_and(|a| a.contains(&json!("192.168.0.0/16")))
            })
            .expect("direct LAN rule present");
        let fallback_pos = routing_rules
            .iter()
            .position(|r| {
                r["outboundTag"] == "proxy"
                    && r["ip"].as_array().is_some_and(|a| a.contains(&json!("0.0.0.0/0")))
            })
            .expect("WG catch-all fallback rule present");
        assert!(
            fallback_pos > lan_pos,
            "catch-all 0.0.0.0/0 rule ({fallback_pos}) must come AFTER `- LAN` ({lan_pos})"
        );
    }

    #[test]
    fn wireguard_ipv4_only_defaults_to_ipv4_dns_and_preserves_specific_allowed_ips() {
        let ini = "[Interface]\nPrivateKey = AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\nAddress = 10.0.0.2/32\n\n[Peer]\nPublicKey = BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB=\nAllowedIPs = 10.99.0.0/16\nEndpoint = 1.2.3.4:51820\n";
        let rules = vec!["- LAN".to_string()];
        let cfg = generate_config_full(&node(ini), 1080, InboundProtocol::Socks, 0, Some(&rules)).unwrap();
        assert_eq!(cfg["dns"]["servers"], json!(["1.1.1.1", "1.0.0.1"]));
        let routing_rules = cfg["routing"]["rules"].as_array().unwrap();
        let spec_pos = routing_rules
            .iter()
            .position(|r| r["outboundTag"] == "proxy" && r["ip"] == json!(["10.99.0.0/16"]))
            .expect("specific WG subnet rule present");
        let lan_pos = routing_rules
            .iter()
            .position(|r| {
                r["outboundTag"] == "direct"
                    && r["ip"].as_array().is_some_and(|a| a.contains(&json!("192.168.0.0/16")))
            })
            .expect("direct LAN rule present");
        assert!(spec_pos < lan_pos, "specific WG subnet must precede `- LAN`");
    }

    #[test]
    fn tuic_and_anytls_configs_and_srs_rules_generate_cleanly() {
        let tuic_uri = "tuic://00000000-0000-0000-0000-000000000001:secret@example.com:8443?sni=sni.example.com&alpn=h3&udp_relay_mode=quic&allow_insecure=1#TUIC";
        let rules = vec![
            "- srs:geoip-private.srs".to_string(),
            "+ https://example.com/geosite-youtube.srs".to_string(),
            "- srs:geosite-category-ads.srs".to_string(),
        ];
        let cfg = generate_config_full(&node(tuic_uri), 1080, InboundProtocol::Socks, 0, Some(&rules)).unwrap();
        let ob = &cfg["outbounds"][0];
        assert_eq!(ob["protocol"], "tuic");
        assert_eq!(ob["settings"]["address"], "example.com");
        assert_eq!(ob["settings"]["port"], 8443);
        assert_eq!(ob["settings"]["uuid"], "00000000-0000-0000-0000-000000000001");
        assert_eq!(ob["settings"]["password"], "secret");
        assert_eq!(ob["settings"]["udpRelayMode"], "quic");
        assert_eq!(ob["streamSettings"]["tlsSettings"]["serverName"], "sni.example.com");
        assert_eq!(ob["streamSettings"]["tlsSettings"]["allowInsecure"], true);

        let routing_rules = cfg["routing"]["rules"].as_array().unwrap();
        assert!(routing_rules.iter().any(|r| r["ruleSet"] == json!(["srs:geoip-private.srs"]) && r["outboundTag"] == "direct"));
        assert!(routing_rules.iter().any(|r| r["ruleSet"] == json!(["https://example.com/geosite-youtube.srs"]) && r["outboundTag"] == "proxy"));
        assert!(routing_rules.iter().any(|r| r["ruleSet"] == json!(["srs:geosite-category-ads.srs"]) && r["outboundTag"] == "block"));

        let anytls_uri = "anytls://mypass@any.example.com:9443?sni=any.example.com&fp=chrome#AnyTLS";
        let cfg2 = generate_config_full(&node(anytls_uri), 1080, InboundProtocol::Socks, 0, None).unwrap();
        let ob2 = &cfg2["outbounds"][0];
        assert_eq!(ob2["protocol"], "anytls");
        assert_eq!(ob2["settings"]["address"], "any.example.com");
        assert_eq!(ob2["settings"]["port"], 9443);
        assert_eq!(ob2["settings"]["password"], "mypass");
        assert_eq!(ob2["streamSettings"]["tlsSettings"]["fingerprint"], "chrome");
    }
}
