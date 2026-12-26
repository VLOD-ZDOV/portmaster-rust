//! Parser for Xray/V2Ray share links and subscription payloads.
//!
//! Supported schemes: `vless://`, `vmess://` (both the Base64-JSON and the
//! `uuid@host:port?...` form), `trojan://`, `ss://` (SIP002, with optional
//! plugins), `socks://`/`socks5://`, `http://`/`https://`,
//! `hysteria://`/`hysteria2://`/`hy2://` and `wireguard://` (Base64-encoded
//! wg-quick configuration).
//!
//! Unknown query parameters are deliberately ignored: panels add their own
//! extensions, and a subscription must not break because of one of them.

use std::collections::hash_map::DefaultHasher;
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::net::IpAddr;

use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine;

use pm_geoip::{country_info, GeoIp};

use crate::model::{Protocol, XrayNode};

/// Errors while parsing a single profile.
#[derive(Debug, Clone, thiserror::Error)]
pub enum ParseError {
    #[error("invalid share link: {0}")]
    Syntax(String),
    #[error("unsupported profile: {0}")]
    Unsupported(String),
    #[error("invalid {0}: {1}")]
    Field(&'static str, String),
}

/// Decoded wg-quick configuration, carried from the share link to the
/// outbound generator.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WireGuardProfile {
    pub secret_key: String,
    pub public_key: String,
    pub pre_shared_key: String,
    /// `host:port` of the first peer, used as the node endpoint.
    pub endpoint: String,
    pub allowed_ips: Vec<String>,
    pub addresses: Vec<String>,
    pub dns: Vec<String>,
    pub mtu: u16,
    pub keep_alive: u16,
    /// AmneziaWG / WireGuard junk-packet count before handshake (`0` = disabled).
    pub jc: u16,
    pub jmin: u16,
    pub jmax: u16,
    /// AmneziaWG random prefix padding sizes (`S1..S4`).
    pub s1: u16,
    pub s2: u16,
    pub s3: u16,
    pub s4: u16,
    /// AmneziaWG message magic headers or ranges (`H1..H4`, e.g. `"12345"` or `"1000-2000"`).
    pub h1: String,
    pub h2: String,
    pub h3: String,
    pub h4: String,
    /// AmneziaWG 1.5 CPS signature templates (`I1..I5`).
    pub i1: String,
    pub i2: String,
    pub i3: String,
    pub i4: String,
    pub i5: String,
}

impl WireGuardProfile {
    /// True when AmneziaWG wire padding or custom headers are active.
    pub fn has_amnezia_obfuscation(&self) -> bool {
        self.s1 > 0
            || self.s2 > 0
            || self.s3 > 0
            || self.s4 > 0
            || (!self.h1.is_empty() && self.h1 != "1")
            || (!self.h2.is_empty() && self.h2 != "2")
            || (!self.h3.is_empty() && self.h3 != "3")
            || (!self.h4.is_empty() && self.h4 != "4")
    }

    /// True when pre-handshake junk or CPS packets are configured.
    pub fn has_junk(&self) -> bool {
        self.jc > 0
            || !self.i1.is_empty()
            || !self.i2.is_empty()
            || !self.i3.is_empty()
            || !self.i4.is_empty()
            || !self.i5.is_empty()
    }
}

/// Fields needed both for the node model and for config generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedProfile {
    pub protocol: Protocol,
    pub name: String,
    pub address: String,
    pub port: u16,
    /// UUID for VLESS/VMess, password for Trojan, user for SOCKS/HTTP,
    /// authentication token for Hysteria.
    pub credential: String,
    /// Shadowsocks method, when applicable.
    pub method: String,
    /// Shadowsocks/SOCKS/HTTP password, when applicable.
    pub password: String,
    pub network: String,
    pub security: String,
    pub path: String,
    pub host: String,
    pub sni: String,
    pub fingerprint: String,
    pub alpn: Vec<String>,
    /// VLESS encryption (`none` by default).
    pub encryption: String,
    /// XTLS flow on VLESS/Trojan users.
    pub flow: String,
    /// gRPC `serviceName` and RAW/KCP `headerType` link parameters.
    pub service_name: String,
    pub header_type: String,
    /// XHTTP (`mode` / optional JSON `extra`), gRPC, KCP, WS, TLS verification & socket options.
    pub xhttp_mode: String,
    pub xhttp_extra: String,
    pub grpc_multi_mode: bool,
    pub grpc_authority: String,
    pub kcp_seed: String,
    pub ws_heartbeat_period: u16,
    pub pinned_peer_cert: String,
    pub verify_peer_cert_by_name: String,
    pub ech_config_list: String,
    pub mux_enabled: bool,
    pub mux_concurrency: i32,
    pub fragment_enabled: bool,
    pub tcp_fast_open: bool,
    pub tcp_keep_alive_interval: u16,
    /// Custom HTTP headers from a `headers={"Name":"value"}` link parameter.
    pub headers: Vec<(String, String)>,
    /// Shadowsocks plugin name and its `plugin-opts` string, when present.
    pub plugin: String,
    pub plugin_opts: String,
    /// Hysteria 2 transport settings.
    pub hy_obfs: String,
    pub hy_obfs_password: String,
    pub hy_pin: String,
    pub hy_mport: String,
    /// TUIC v5 UDP relay mode (`"native"` or `"quic"`).
    pub tuic_udp_relay_mode: String,
    /// Allow insecure TLS certificate verification (used by TUIC/AnyTLS self-signed servers).
    pub allow_insecure: bool,
    /// Reality parameters for VLESS / Trojan over Reality.
    pub reality_public_key: String,
    pub reality_short_id: String,
    pub reality_spider_x: String,
    /// Present for `wireguard://` links.
    pub wireguard: Option<WireGuardProfile>,
}

/// Percent-decodes a token (UTF-8 lossy), as share links use query escaping.
pub(crate) fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len()
                && bytes[i + 1].is_ascii_hexdigit()
                && bytes[i + 2].is_ascii_hexdigit() =>
            {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
                if let Some(byte) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    out.push(byte);
                    i += 3;
                    continue;
                }
                out.push(b'%');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Decodes a name/token: percent encoding first, then Base64 when the result
/// is a valid Base64 string that decodes to printable UTF-8 (VMess links often
/// carry Base64 names).
pub(crate) fn decode_text(raw: &str) -> String {
    let percent = percent_decode(raw);
    if percent.len() >= 4
        && percent
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'-' | b'_' | b'='))
    {
        for engine in [URL_SAFE_NO_PAD, URL_SAFE, STANDARD_NO_PAD, STANDARD] {
            if let Ok(bytes) = engine.decode(percent.as_bytes()) {
                if let Ok(text) = String::from_utf8(bytes) {
                    if !text.is_empty() && !text.chars().any(char::is_control) {
                        return text;
                    }
                }
            }
        }
    }
    percent
}

fn decode_base64(raw: &str) -> Option<Vec<u8>> {
    let raw = raw.trim();
    for engine in [URL_SAFE_NO_PAD, URL_SAFE, STANDARD_NO_PAD, STANDARD] {
        if let Ok(bytes) = engine.decode(raw.as_bytes()) {
            return Some(bytes);
        }
    }
    None
}

fn query_params(query: &str) -> BTreeMap<String, String> {
    let mut params = BTreeMap::new();
    if query.is_empty() {
        return params;
    }
    for item in query.split('&') {
        if item.is_empty() {
            continue;
        }
        let (key, value) = item.split_once('=').unwrap_or((item, ""));
        params.insert(percent_decode(key).to_ascii_lowercase(), percent_decode(value));
    }
    params
}

/// Validates that a proxy server host is a real address and not a placeholder/advertising entry.
pub fn is_valid_proxy_host(host: &str) -> bool {
    let host = host.trim().trim_start_matches('[').trim_end_matches(']');
    if host.is_empty() {
        return false;
    }
    // Reject dummy/placeholder hosts commonly used for ads (e.g. host "1", "0.0.0.0", "127.0.0.1")
    if host == "1" || host == "0.0.0.0" || host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost") {
        return false;
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => !v4.is_unspecified() && !v4.is_loopback() && !v4.is_broadcast(),
            IpAddr::V6(v6) => !v6.is_unspecified() && !v6.is_loopback(),
        };
    }
    // Reject pure numbers without dots (like "1", "123")
    if host.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    if host.contains(' ') || host.contains('/') || host.contains('\\') || host.contains('?') || host.contains('#') {
        return false;
    }
    host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_')
}

/// Splits `host:port`, understanding bracketed IPv6 addresses.
fn split_endpoint(authority: &str, default_port: u16) -> Result<(String, u16), ParseError> {
    let authority = authority.trim_end_matches('/');
    let (host, port_text) = if let Some(rest) = authority.strip_prefix('[') {
        let end = rest.find(']').ok_or_else(|| ParseError::Syntax("unclosed IPv6 bracket".into()))?;
        let host = &rest[..end];
        let after = &rest[end + 1..];
        let port = if after.is_empty() {
            ""
        } else if let Some(p) = after.strip_prefix(':') {
            p
        } else {
            return Err(ParseError::Syntax("invalid IPv6 authority".into()));
        };
        (host, port)
    } else if authority.matches(':').count() == 1 {
        let (host, port) = authority.split_once(':').expect("single colon");
        (host, port)
    } else {
        (authority, "")
    };
    if host.is_empty() {
        return Err(ParseError::Syntax("missing server address".into()));
    }
    if !is_valid_proxy_host(host) {
        return Err(ParseError::Syntax(format!("invalid or dummy proxy host: {host}")));
    }
    let port = if port_text.is_empty() {
        default_port
    } else {
        port_text
            .parse::<u16>()
            .map_err(|error| ParseError::Field("port", error.to_string()))?
    };
    if port == 0 {
        return Err(ParseError::Field("port", "port must not be zero".into()));
    }
    Ok((host.to_string(), port))
}

/// Splits `userinfo@authority`, treating user info as optional.
fn split_userinfo(authority: &str) -> (Option<String>, &str) {
    match authority.split_once('@') {
        Some((user, endpoint)) => (Some(user.to_string()), endpoint),
        None => (None, authority),
    }
}

fn default_profile(protocol: Protocol, name: &str) -> ParsedProfile {
    ParsedProfile {
        protocol,
        name: name.to_string(),
        address: String::new(),
        port: 0,
        credential: String::new(),
        method: String::new(),
        password: String::new(),
        network: "raw".to_string(),
        security: "none".to_string(),
        path: String::new(),
        host: String::new(),
        sni: String::new(),
        fingerprint: String::new(),
        alpn: Vec::new(),
        encryption: String::new(),
        flow: String::new(),
        service_name: String::new(),
        header_type: String::new(),
        xhttp_mode: String::new(),
        xhttp_extra: String::new(),
        grpc_multi_mode: false,
        grpc_authority: String::new(),
        kcp_seed: String::new(),
        ws_heartbeat_period: 0,
        pinned_peer_cert: String::new(),
        verify_peer_cert_by_name: String::new(),
        ech_config_list: String::new(),
        mux_enabled: false,
        mux_concurrency: 0,
        fragment_enabled: false,
        tcp_fast_open: false,
        tcp_keep_alive_interval: 0,
        headers: Vec::new(),
        plugin: String::new(),
        plugin_opts: String::new(),
        hy_obfs: String::new(),
        hy_obfs_password: String::new(),
        hy_pin: String::new(),
        hy_mport: String::new(),
        tuic_udp_relay_mode: String::new(),
        allow_insecure: false,
        reality_public_key: String::new(),
        reality_short_id: String::new(),
        reality_spider_x: String::new(),
        wireguard: None,
    }
}

fn apply_stream_params(profile: &mut ParsedProfile, params: &BTreeMap<String, String>) {
    if let Some(network) = params.get("type").or_else(|| params.get("network")) {
        profile.network = normalize_network(network);
    }
    if let Some(security) = params.get("security") {
        profile.security = normalize_security(security);
    }
    if let Some(path) = params.get("path") {
        profile.path = path.clone();
    }
    if let Some(host) = params.get("host") {
        profile.host = host.clone();
    }
    if let Some(sni) = params.get("sni").or_else(|| params.get("peer")) {
        profile.sni = sni.clone();
    } else if let Some(host) = params.get("host") {
        profile.sni = host.clone();
    }
    if let Some(fp) = params.get("fp") {
        profile.fingerprint = fp.clone();
    }
    if let Some(alpn) = params.get("alpn") {
        profile.alpn = alpn
            .split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect();
    }
    if let Some(flow) = params.get("flow") {
        profile.flow = flow.clone();
    }
    if let Some(encryption) = params.get("encryption") {
        profile.encryption = encryption.clone();
    }
    if let Some(header_type) = params.get("headertype") {
        profile.header_type = header_type.clone();
    }
    if let Some(pbk) = params
        .get("pbk")
        .or_else(|| params.get("publickey"))
        .or_else(|| params.get("public_key"))
    {
        profile.reality_public_key = pbk.clone();
    }
    if let Some(sid) = params
        .get("sid")
        .or_else(|| params.get("shortid"))
        .or_else(|| params.get("short_id"))
    {
        profile.reality_short_id = sid.clone();
    }
    if let Some(spx) = params
        .get("spx")
        .or_else(|| params.get("spiderx"))
        .or_else(|| params.get("spider_x"))
    {
        profile.reality_spider_x = spx.clone();
    }
    if let Some(service_name) = params
        .get("servicename")
        .or_else(|| params.get("service-name"))
    {
        profile.service_name = service_name.clone();
    }
    if let Some(mode) = params.get("mode") {
        if profile.network == "grpc" && mode.eq_ignore_ascii_case("multi") {
            profile.grpc_multi_mode = true;
        } else {
            profile.xhttp_mode = mode.clone();
        }
    }
    if let Some(extra) = params.get("extra") {
        profile.xhttp_extra = extra.clone();
    }
    if let Some(mm) = params.get("multimode").or_else(|| params.get("grpc_multimode")) {
        profile.grpc_multi_mode = mm == "1" || mm.eq_ignore_ascii_case("true") || mm.eq_ignore_ascii_case("multi");
    }
    if let Some(auth) = params.get("authority") {
        profile.grpc_authority = auth.clone();
    }
    if let Some(seed) = params.get("seed") {
        profile.kcp_seed = seed.clone();
    }
    if let Some(hb) = params.get("heartbeat").or_else(|| params.get("heartbeatperiod")) {
        if let Ok(v) = hb.parse::<u16>() {
            profile.ws_heartbeat_period = v;
        }
    }
    if let Some(pcs) = params.get("pcs").or_else(|| params.get("pinnedpeercertsha256")) {
        profile.pinned_peer_cert = pcs.clone();
    }
    if let Some(vcn) = params.get("vcn").or_else(|| params.get("verifypeercertbyname")) {
        profile.verify_peer_cert_by_name = vcn.clone();
    }
    if let Some(ech) = params.get("ech").or_else(|| params.get("echconfiglist")) {
        profile.ech_config_list = ech.clone();
    }
    if let Some(mux) = params.get("mux") {
        profile.mux_enabled = mux == "1" || mux.eq_ignore_ascii_case("true");
    }
    if let Some(mc) = params.get("muxconcurrency").or_else(|| params.get("concurrency")) {
        if let Ok(v) = mc.parse::<i32>() {
            profile.mux_concurrency = v;
            if v > 0 {
                profile.mux_enabled = true;
            }
        }
    }
    if let Some(frag) = params.get("frag").or_else(|| params.get("fragment")) {
        profile.fragment_enabled = frag == "1" || frag.eq_ignore_ascii_case("true");
    }
    if let Some(tfo) = params.get("tfo").or_else(|| params.get("tcpfastopen")) {
        profile.tcp_fast_open = tfo == "1" || tfo.eq_ignore_ascii_case("true");
    }
    if let Some(ka) = params.get("keepalive").or_else(|| params.get("tcpkeepaliveinterval")) {
        if let Ok(v) = ka.parse::<u16>() {
            profile.tcp_keep_alive_interval = v;
        }
    }
    if let Some(raw) = params.get("headers") {
        profile.headers = parse_headers(raw);
    }
}

/// Parses a `headers={"Name":"value",...}` link parameter. A malformed value
/// is ignored rather than rejecting the whole profile.
fn parse_headers(raw: &str) -> Vec<(String, String)> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(raw) else {
        return Vec::new();
    };
    let Some(object) = value.as_object() else {
        return Vec::new();
    };
    object
        .iter()
        .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_string())))
        .collect()
}

/// Maps share-link transport names to the names accepted by xray-rs.
pub(crate) fn normalize_network(network: &str) -> String {
    match network.trim().to_ascii_lowercase().as_str() {
        "" | "tcp" | "raw" => "raw".to_string(),
        "websocket" | "ws" => "ws".to_string(),
        "httpupgrade" => "httpupgrade".to_string(),
        "h2" | "xhttp" | "splithttp" => "xhttp".to_string(),
        "grpc" => "grpc".to_string(),
        "kcp" | "mkcp" => "kcp".to_string(),
        "quic" | "hysteria" | "hysteria2" => "hysteria".to_string(),
        other => other.to_string(),
    }
}

fn normalize_security(security: &str) -> String {
    match security.trim().to_ascii_lowercase().as_str() {
        "" | "none" | "auto" => "none".to_string(),
        "tls" | "reality" => security.trim().to_ascii_lowercase(),
        other => other.to_string(),
    }
}

fn parse_vless(body: &str, name: Option<String>) -> Result<ParsedProfile, ParseError> {
    let (authority, query) = body.split_once('?').unwrap_or((body, ""));
    let (id, endpoint) = authority
        .split_once('@')
        .ok_or_else(|| ParseError::Syntax("VLESS link needs uuid@host:port".into()))?;
    let (address, port) = split_endpoint(endpoint, 443)?;
    let mut profile = default_profile(Protocol::Vless, &name.unwrap_or_else(|| "VLESS".into()));
    profile.address = address;
    profile.port = port;
    profile.credential = percent_decode(id);
    let params = query_params(query);
    apply_stream_params(&mut profile, &params);
    if profile.encryption.is_empty() {
        profile.encryption = "none".into();
    }
    Ok(profile)
}

fn parse_vmess(body: &str, fragment: Option<&str>) -> Result<ParsedProfile, ParseError> {
    if body.contains('@') {
        let (authority, query) = body.split_once('?').unwrap_or((body, ""));
        let (id, endpoint) = authority
            .split_once('@')
            .ok_or_else(|| ParseError::Syntax("VMess link needs uuid@host:port".into()))?;
        let (address, port) = split_endpoint(endpoint, 443)?;
        let mut profile = default_profile(Protocol::Vmess, "VMess");
        profile.address = address;
        profile.port = port;
        profile.credential = percent_decode(id);
        let params = query_params(query);
        apply_stream_params(&mut profile, &params);
        if let Some(name) = fragment {
            profile.name = decode_text(name);
        }
        return Ok(profile);
    }

    let decoded = decode_base64(body)
        .ok_or_else(|| ParseError::Syntax("VMess body is not valid Base64".into()))?;
    let json: serde_json::Value = serde_json::from_slice(&decoded)
        .map_err(|error| ParseError::Syntax(format!("VMess JSON: {error}")))?;
    let field = |key: &str| {
        json.get(key)
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .to_string()
    };
    // v2rayN/panel emit `port` as a string; accept both spellings.
    let port = json
        .get("port")
        .and_then(|value| {
            value.as_u64().or_else(|| value.as_str().and_then(|s| s.parse::<u64>().ok()))
        })
        .and_then(|value| u16::try_from(value).ok())
        .ok_or_else(|| ParseError::Field("port", "missing or out of range".into()))?;
    if port == 0 {
        return Err(ParseError::Field("port", "port must not be zero".into()));
    }
    let name = fragment.map(decode_text).unwrap_or_else(|| field("ps"));
    let mut profile = default_profile(Protocol::Vmess, &if name.is_empty() { "VMess".into() } else { name });
    profile.address = field("add");
    profile.port = port;
    profile.credential = field("id");
    if profile.address.is_empty() || profile.credential.is_empty() {
        return Err(ParseError::Syntax("VMess JSON needs add and id".into()));
    }
    let network = field("net");
    let network = if network.is_empty() { field("type") } else { network };
    profile.network = normalize_network(&network);
    let security = field("tls");
    profile.security = normalize_security(&security);
    let scy = field("scy");
    if scy.eq_ignore_ascii_case("tls") || scy.eq_ignore_ascii_case("reality") {
        if profile.security == "none" {
            profile.security = scy.to_ascii_lowercase();
        }
    } else if !scy.is_empty() {
        profile.method = scy;
    }
    if profile.method.is_empty() {
        profile.method = "auto".into();
    }
    profile.path = field("path");
    profile.host = field("host");
    let sni = field("sni");
    profile.sni = if sni.is_empty() { field("sny") } else { sni };
    profile.fingerprint = field("fp");
    profile.flow = field("flow");
    profile.header_type = field("headerType");
    profile.service_name = field("serviceName");
    profile.xhttp_mode = field("mode");
    profile.xhttp_extra = field("extra");
    profile.grpc_authority = field("authority");
    profile.kcp_seed = field("seed");
    profile.pinned_peer_cert = field("pcs");
    profile.verify_peer_cert_by_name = field("vcn");
    profile.ech_config_list = field("ech");
    profile.reality_spider_x = field("spx");
    if matches!(field("multiMode").to_ascii_lowercase().as_str(), "1" | "true" | "multi") {
        profile.grpc_multi_mode = true;
    }
    if let Ok(mc) = field("muxConcurrency").parse::<i32>() {
        profile.mux_concurrency = mc;
        if mc > 0 {
            profile.mux_enabled = true;
        }
    }
    if matches!(field("mux").to_ascii_lowercase().as_str(), "1" | "true") {
        profile.mux_enabled = true;
    }
    if let Ok(hb) = field("heartbeat").parse::<u16>() {
        profile.ws_heartbeat_period = hb;
    }
    if matches!(field("frag").to_ascii_lowercase().as_str(), "1" | "true") {
        profile.fragment_enabled = true;
    }
    if matches!(field("tfo").to_ascii_lowercase().as_str(), "1" | "true") {
        profile.tcp_fast_open = true;
    }
    let alpn = field("alpn");
    if !alpn.is_empty() {
        profile.alpn = alpn
            .split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect();
    }
    Ok(profile)
}

fn parse_trojan(body: &str, name: Option<String>) -> Result<ParsedProfile, ParseError> {
    let (authority, query) = body.split_once('?').unwrap_or((body, ""));
    let (userinfo, endpoint) = split_userinfo(authority);
    let password = userinfo
        .map(|value| percent_decode(&value))
        .ok_or_else(|| ParseError::Syntax("Trojan link needs password@host:port".into()))?;
    let (address, port) = split_endpoint(endpoint, 443)?;
    let mut profile = default_profile(Protocol::Trojan, &name.unwrap_or_else(|| "Trojan".into()));
    profile.address = address;
    profile.port = port;
    profile.password = password;
    let params = query_params(query);
    apply_stream_params(&mut profile, &params);
    // Trojan is always TLS on the wire unless the link explicitly says none.
    if !params.contains_key("security") {
        profile.security = "tls".to_string();
    }
    Ok(profile)
}

fn parse_shadowsocks(body: &str, name: Option<String>) -> Result<ParsedProfile, ParseError> {
    let (authority, query) = body.split_once('?').unwrap_or((body, ""));
    let (userinfo, endpoint) = split_userinfo(authority);
    let userinfo = userinfo.ok_or_else(|| ParseError::Syntax("SS link needs credentials".into()))?;
    let decoded = if userinfo.contains(':') {
        percent_decode(&userinfo)
    } else {
        let bytes = decode_base64(&userinfo)
            .ok_or_else(|| ParseError::Syntax("invalid SS user info".into()))?;
        String::from_utf8(bytes)
            .map_err(|error| ParseError::Syntax(format!("invalid SS user info: {error}")))?
    };
    let (method, password) = decoded
        .split_once(':')
        .ok_or_else(|| ParseError::Syntax("SS credentials need method:password".into()))?;
    if method.is_empty() || password.is_empty() {
        return Err(ParseError::Syntax("empty SS credentials".into()));
    }
    let (address, port) = split_endpoint(endpoint, 8388)?;
    let mut profile = default_profile(
        Protocol::Shadowsocks,
        &name.unwrap_or_else(|| "Shadowsocks".into()),
    );
    profile.address = address;
    profile.port = port;
    profile.method = method.to_ascii_lowercase();
    profile.password = password.to_string();
    let params = query_params(query);
    if let Some(plugin) = params.get("plugin") {
        profile.plugin = plugin.clone();
    }
    if let Some(opts) = params
        .get("plugin-opts")
        .or_else(|| params.get("pluginopts"))
        .or_else(|| params.get("plugin_opts"))
        .or_else(|| params.get("plugin-options"))
    {
        profile.plugin_opts = opts.clone();
    }
    // Some panel links put all plugin options into a single `plugin` value,
    // e.g. `plugin=obfs-local%3Bobfs%3Dhttp`.
    if profile.plugin_opts.is_empty() {
        let split = profile.plugin.split_once(';').map(|(plugin, opts)| {
            (plugin.to_string(), opts.to_string())
        });
        if let Some((plugin, opts)) = split {
            profile.plugin = plugin;
            profile.plugin_opts = opts;
        }
    }
    Ok(profile)
}

fn parse_credentials(userinfo: &str) -> (String, String) {
    let decoded = if userinfo.contains(':') {
        percent_decode(userinfo)
    } else if let Some(bytes) = decode_base64(userinfo) {
        match std::str::from_utf8(&bytes) {
            Ok(s) if s.contains(':') && !s.bytes().any(|b| b.is_ascii_control()) => {
                s.to_string()
            }
            _ => percent_decode(userinfo),
        }
    } else {
        percent_decode(userinfo)
    };
    decoded
        .split_once(':')
        .map_or((decoded.clone(), String::new()), |(user, pass)| {
            (user.to_string(), pass.to_string())
        })
}

fn parse_socks(body: &str, name: Option<String>) -> Result<ParsedProfile, ParseError> {
    let (authority, query) = body.split_once('?').unwrap_or((body, ""));
    if !query.is_empty() {
        return Err(ParseError::Unsupported("SOCKS link query parameters".into()));
    }
    let (userinfo, endpoint) = split_userinfo(authority);
    let (address, port) = split_endpoint(endpoint, 1080)?;
    let mut profile = default_profile(Protocol::Socks, &name.unwrap_or_else(|| "SOCKS5".into()));
    profile.address = address;
    profile.port = port;
    if let Some(userinfo) = userinfo {
        let (user, pass) = parse_credentials(&userinfo);
        if !user.is_empty() || !pass.is_empty() {
            profile.credential = user;
            profile.password = pass;
        }
    }
    Ok(profile)
}

fn parse_http(body: &str, name: Option<String>, tls: bool) -> Result<ParsedProfile, ParseError> {
    let (authority, query) = body.split_once('?').unwrap_or((body, ""));
    if !query.is_empty() {
        return Err(ParseError::Unsupported("HTTP link query parameters".into()));
    }
    let (userinfo, endpoint) = split_userinfo(authority);
    let (address, port) = split_endpoint(endpoint, if tls { 443 } else { 80 })?;
    let mut profile = default_profile(
        Protocol::Http,
        &name.unwrap_or_else(|| if tls { "HTTPS" } else { "HTTP" }.into()),
    );
    profile.address = address.clone();
    profile.port = port;
    profile.security = if tls { "tls".to_string() } else { "none".to_string() };
    profile.sni = if tls { address } else { String::new() };
    if let Some(userinfo) = userinfo {
        let (user, pass) = parse_credentials(&userinfo);
        if !user.is_empty() {
            profile.credential = user;
            profile.password = pass;
        }
    }
    Ok(profile)
}

/// Splits a Hysteria endpoint, allowing the port range/port hopping syntax
/// (`host:1000-2000`, `host:1000,2001`) used by Hysteria 2 links. The first
/// port becomes the node port; the full range is kept for config generation.
fn split_hysteria_endpoint(endpoint: &str) -> Result<(String, u16, String), ParseError> {
    let endpoint = endpoint.trim_end_matches('/');
    let (host, port_text) = if let Some(rest) = endpoint.strip_prefix('[') {
        let end = rest.find(']').ok_or_else(|| ParseError::Syntax("unclosed IPv6 bracket".into()))?;
        let host = &rest[..end];
        let after = &rest[end + 1..];
        let port = if after.is_empty() {
            ""
        } else if let Some(p) = after.strip_prefix(':') {
            p
        } else {
            return Err(ParseError::Syntax("invalid IPv6 authority".into()));
        };
        (host, port)
    } else {
        match endpoint.rsplit_once(':') {
            Some((host, port)) if !port.contains(':') => (host, port),
            _ => (endpoint, ""),
        }
    };
    if host.is_empty() {
        return Err(ParseError::Syntax("missing server address".into()));
    }
    if port_text.is_empty() {
        return Ok((host.to_string(), 443, String::new()));
    }
    if port_text.contains(['-', ',']) {
        let first = port_text
            .split(['-', ','])
            .next()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ParseError::Field("port", "empty port range".into()))?;
        let port = first
            .parse::<u16>()
            .map_err(|error| ParseError::Field("port", error.to_string()))?;
        if port == 0 {
            return Err(ParseError::Field("port", "port must not be zero".into()));
        }
        return Ok((host.to_string(), port, port_text.to_string()));
    }
    let port = port_text
        .parse::<u16>()
        .map_err(|error| ParseError::Field("port", error.to_string()))?;
    if port == 0 {
        return Err(ParseError::Field("port", "port must not be zero".into()));
    }
    Ok((host.to_string(), port, String::new()))
}

fn parse_hysteria(body: &str, name: Option<String>) -> Result<ParsedProfile, ParseError> {
    let (authority, query) = body.split_once('?').unwrap_or((body, ""));
    let (auth, endpoint) = match authority.split_once('@') {
        Some((auth, endpoint)) => (percent_decode(auth), endpoint),
        None => (String::new(), authority),
    };
    let (address, port, port_range) = split_hysteria_endpoint(endpoint)?;
    let mut profile = default_profile(
        Protocol::Hysteria2,
        &name.unwrap_or_else(|| "Hysteria 2".into()),
    );
    profile.address = address.clone();
    profile.port = port;
    profile.network = "hysteria".into();
    profile.security = "tls".into();
    profile.sni = address;
    profile.alpn = vec!["h3".into()];
    profile.hy_mport = port_range;
    profile.credential = auth;

    let params = query_params(query);
    if let Some(sni) = params.get("sni") {
        profile.sni = sni.clone();
    }
    if let Some(fingerprint) = params.get("fp") {
        profile.fingerprint = fingerprint.clone();
    }
    if let Some(pin) = params.get("pinsha256").or_else(|| params.get("pin")) {
        profile.hy_pin = pin.replace([':', '-'], "");
    }
    // `insecure`/`allowInsecure` are intentionally ignored: both xray-rs and
    // Xray-core refuse unverified TLS, and a pin replaces the CA check.
    if let Some(obfs) = params.get("obfs") {
        profile.hy_obfs = obfs.clone();
    }
    if let Some(password) = params
        .get("obfs-password")
        .or_else(|| params.get("obfspassword"))
    {
        profile.hy_obfs_password = password.clone();
    }
    if let Some(mport) = params.get("mport") {
        profile.hy_mport = mport.clone();
    }
    // Hysteria 1 links carry the token in the query instead of the userinfo.
    if profile.credential.is_empty() {
        if let Some(auth) = params.get("auth") {
            profile.credential = auth.clone();
        }
    }
    if profile.credential.is_empty() {
        return Err(ParseError::Syntax("Hysteria link needs authentication".into()));
    }
    Ok(profile)
}

fn parse_tuic(body: &str, name: Option<String>) -> Result<ParsedProfile, ParseError> {
    let (authority, query) = body.split_once('?').unwrap_or((body, ""));
    let (userinfo, endpoint) = authority
        .split_once('@')
        .ok_or_else(|| ParseError::Syntax("TUIC link missing userinfo@host".into()))?;
    let (uuid_raw, pass_raw) = userinfo.split_once(':').unwrap_or((userinfo, ""));
    let uuid = percent_decode(uuid_raw).trim().to_string();
    let password = percent_decode(pass_raw);
    if uuid.is_empty() {
        return Err(ParseError::Syntax("TUIC link missing uuid".into()));
    }
    let endpoint = endpoint.trim_end_matches('/');
    let (address, port) = split_endpoint(endpoint, 443)?;
    let mut profile = default_profile(Protocol::Tuic, &name.unwrap_or_else(|| "TUIC".into()));
    profile.address = address.clone();
    profile.port = port;
    profile.credential = uuid;
    profile.password = password;
    profile.network = "tcp".into();
    profile.security = "tls".into();
    profile.sni = address;
    profile.alpn = vec!["h3".into()];
    profile.tuic_udp_relay_mode = "native".into();

    let params = query_params(query);
    if let Some(sni) = params.get("sni").filter(|s| !s.is_empty()) {
        profile.sni = sni.clone();
    }
    if let Some(alpn) = params.get("alpn").filter(|s| !s.is_empty()) {
        let parsed: Vec<String> = alpn
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        if !parsed.is_empty() {
            profile.alpn = parsed;
        }
    }
    if let Some(mode) = params
        .get("udp_relay_mode")
        .or_else(|| params.get("udprelaymode"))
        .filter(|s| !s.is_empty())
    {
        profile.tuic_udp_relay_mode = mode.to_ascii_lowercase();
    }
    if let Some(ins) = params
        .get("allow_insecure")
        .or_else(|| params.get("allowinsecure"))
        .or_else(|| params.get("insecure"))
    {
        profile.allow_insecure = matches!(ins.to_ascii_lowercase().as_str(), "1" | "true" | "yes");
    }
    Ok(profile)
}

fn parse_anytls(body: &str, name: Option<String>) -> Result<ParsedProfile, ParseError> {
    let (authority, query) = body.split_once('?').unwrap_or((body, ""));
    let (pass_raw, endpoint) = authority
        .split_once('@')
        .ok_or_else(|| ParseError::Syntax("AnyTLS link missing password@host".into()))?;
    let password = percent_decode(pass_raw);
    if password.is_empty() {
        return Err(ParseError::Syntax("AnyTLS link missing password".into()));
    }
    let endpoint = endpoint.trim_end_matches('/');
    let (address, port) = split_endpoint(endpoint, 443)?;
    let mut profile = default_profile(Protocol::AnyTls, &name.unwrap_or_else(|| "AnyTLS".into()));
    profile.address = address.clone();
    profile.port = port;
    profile.password = password;
    profile.network = "tcp".into();
    profile.security = "tls".into();
    profile.sni = address;

    let params = query_params(query);
    apply_stream_params(&mut profile, &params);
    if let Some(ins) = params
        .get("insecure")
        .or_else(|| params.get("allow_insecure"))
        .or_else(|| params.get("allowinsecure"))
    {
        profile.allow_insecure = matches!(ins.to_ascii_lowercase().as_str(), "1" | "true" | "yes");
    }
    Ok(profile)
}

type WgFields = BTreeMap<String, Vec<String>>;

/// Parses the key/value sections of a wg-quick configuration. Unknown keys
/// are ignored so a future wg-quick option cannot break a subscription.
fn wg_fields(text: &str) -> Result<(WgFields, Vec<WgFields>), ParseError> {
    let mut interface = WgFields::new();
    let mut peers = Vec::new();
    let mut in_interface = false;
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.eq_ignore_ascii_case("[Interface]") {
            if in_interface || !peers.is_empty() {
                return Err(ParseError::Syntax("duplicate [Interface] section".into()));
            }
            in_interface = true;
            continue;
        }
        if line.eq_ignore_ascii_case("[Peer]") {
            if !in_interface {
                return Err(ParseError::Syntax("[Peer] without [Interface]".into()));
            }
            peers.push(WgFields::new());
            continue;
        }
        if !in_interface {
            return Err(ParseError::Syntax("field outside a WireGuard section".into()));
        }
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| ParseError::Syntax("WireGuard field needs '='".into()))?;
        let fields = peers.last_mut().unwrap_or(&mut interface);
        fields
            .entry(key.trim().to_ascii_lowercase())
            .or_default()
            .push(value.trim().to_string());
    }
    if !in_interface || peers.is_empty() {
        return Err(ParseError::Syntax("WireGuard needs [Interface] and [Peer]".into()));
    }
    Ok((interface, peers))
}

fn wg_one(fields: &WgFields, key: &str) -> String {
    fields
        .get(key)
        .and_then(|values| values.first())
        .cloned()
        .unwrap_or_default()
}

fn wg_list(fields: &WgFields, key: &str) -> Vec<String> {
    fields
        .get(key)
        .map(|values| {
            values
                .iter()
                .flat_map(|value| value.split(','))
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn parse_optional_u16(raw: &str, field: &'static str) -> Result<u16, ParseError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(0);
    }
    trimmed
        .parse::<u16>()
        .map_err(|error| ParseError::Field(field, error.to_string()))
}

fn wireguard_profile_from_ini(
    interface: &WgFields,
    peer: &WgFields,
    secret_key: String,
    public_key: String,
    endpoint: String,
) -> Result<WireGuardProfile, ParseError> {
    let mtu = wg_one(interface, "mtu").parse::<u16>().unwrap_or(1420);
    let keep_alive = match wg_one(peer, "persistentkeepalive").to_ascii_lowercase().as_str() {
        "off" => 0,
        value => value.parse::<u16>().unwrap_or(0),
    };
    let mut allowed_ips = wg_list(peer, "allowedips");
    let addresses = wg_list(interface, "address");
    if allowed_ips.is_empty() {
        let has_v6 = addresses.iter().any(|a| a.contains(':'));
        allowed_ips = if addresses.is_empty() || has_v6 {
            vec!["0.0.0.0/0".to_string(), "::/0".to_string()]
        } else {
            vec!["0.0.0.0/0".to_string()]
        };
    }
    Ok(WireGuardProfile {
        secret_key,
        public_key,
        pre_shared_key: wg_one(peer, "presharedkey"),
        endpoint,
        allowed_ips,
        addresses,
        dns: wg_list(interface, "dns"),
        mtu,
        keep_alive,
        jc: parse_optional_u16(&wg_one(interface, "jc"), "jc")?,
        jmin: parse_optional_u16(&wg_one(interface, "jmin"), "jmin")?,
        jmax: parse_optional_u16(&wg_one(interface, "jmax"), "jmax")?,
        s1: parse_optional_u16(&wg_one(interface, "s1"), "s1")?,
        s2: parse_optional_u16(&wg_one(interface, "s2"), "s2")?,
        s3: parse_optional_u16(&wg_one(interface, "s3"), "s3")?,
        s4: parse_optional_u16(&wg_one(interface, "s4"), "s4")?,
        h1: wg_one(interface, "h1"),
        h2: wg_one(interface, "h2"),
        h3: wg_one(interface, "h3"),
        h4: wg_one(interface, "h4"),
        i1: wg_one(interface, "i1"),
        i2: wg_one(interface, "i2"),
        i3: wg_one(interface, "i3"),
        i4: wg_one(interface, "i4"),
        i5: wg_one(interface, "i5"),
    })
}

fn parse_wireguard(body: &str, name: Option<String>) -> Result<ParsedProfile, ParseError> {
    if body.contains('@') {
        let (authority, query) = body.split_once('?').unwrap_or((body, ""));
        let (userinfo, endpoint_str) = split_userinfo(authority);
        let secret_key = userinfo
            .map(|u| percent_decode(&u))
            .ok_or_else(|| ParseError::Field("privatekey", "missing userinfo private key".into()))?;
        let (address, port) = split_endpoint(endpoint_str, 51820)?;
        let endpoint = format!("{address}:{port}");
        let params = query_params(query);
        let public_key = params
            .get("publickey")
            .or_else(|| params.get("public_key"))
            .or_else(|| params.get("pbk"))
            .cloned()
            .ok_or_else(|| ParseError::Syntax("WireGuard URL needs publickey parameter".into()))?;
        let pre_shared_key = params
            .get("presharedkey")
            .or_else(|| params.get("preshared_key"))
            .or_else(|| params.get("psk"))
            .cloned()
            .unwrap_or_default();
        let addresses = params
            .get("address")
            .or_else(|| params.get("ip"))
            .map(|v| v.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect())
            .unwrap_or_else(|| vec!["10.0.0.2/32".to_string()]);
        let allowed_ips = params
            .get("allowedips")
            .or_else(|| params.get("allowed_ips"))
            .map(|v| v.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect())
            .unwrap_or_else(|| {
                let has_v6 = addresses.iter().any(|a| a.contains(':'));
                if addresses.is_empty() || has_v6 {
                    vec!["0.0.0.0/0".to_string(), "::/0".to_string()]
                } else {
                    vec!["0.0.0.0/0".to_string()]
                }
            });
        let dns = params
            .get("dns")
            .map(|v| v.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect())
            .unwrap_or_default();
        let mtu = params
            .get("mtu")
            .and_then(|v| v.parse::<u16>().ok())
            .unwrap_or(1420);
        let keep_alive = params
            .get("persistentkeepalive")
            .or_else(|| params.get("keepalive"))
            .or_else(|| params.get("keep_alive"))
            .and_then(|v| v.parse::<u16>().ok())
            .unwrap_or(25);
        let param_u16 = |k: &'static str| -> Result<u16, ParseError> {
            match params.get(k) {
                Some(v) => parse_optional_u16(v, k),
                None => Ok(0),
            }
        };
        let param_str = |k: &str| params.get(k).cloned().unwrap_or_default();

        let mut profile = default_profile(
            Protocol::Wireguard,
            &name.unwrap_or_else(|| "WireGuard".into()),
        );
        profile.address = address;
        profile.port = port;
        profile.wireguard = Some(WireGuardProfile {
            secret_key,
            public_key,
            pre_shared_key,
            endpoint,
            allowed_ips,
            addresses,
            dns,
            mtu,
            keep_alive,
            jc: param_u16("jc")?,
            jmin: param_u16("jmin")?,
            jmax: param_u16("jmax")?,
            s1: param_u16("s1")?,
            s2: param_u16("s2")?,
            s3: param_u16("s3")?,
            s4: param_u16("s4")?,
            h1: param_str("h1"),
            h2: param_str("h2"),
            h3: param_str("h3"),
            h4: param_str("h4"),
            i1: param_str("i1"),
            i2: param_str("i2"),
            i3: param_str("i3"),
            i4: param_str("i4"),
            i5: param_str("i5"),
        });
        return Ok(profile);
    }

    // Panels encode the whole wg-quick / AmneziaWG file as Base64 in the link body;
    // accept a percent-encoded plain file as a fallback.
    let decoded = decode_base64(body).unwrap_or_else(|| percent_decode(body).into_bytes());
    let text = String::from_utf8_lossy(&decoded);
    let (interface, peers) = wg_fields(&text)?;
    let secret_key = wg_one(&interface, "privatekey");
    if secret_key.is_empty() {
        return Err(ParseError::Field("privatekey", "missing".into()));
    }
    let peer = &peers[0];
    let public_key = wg_one(peer, "publickey");
    let endpoint = wg_one(peer, "endpoint");
    if public_key.is_empty() || endpoint.is_empty() {
        return Err(ParseError::Syntax("WireGuard peer needs PublicKey and Endpoint".into()));
    }
    let (address, port) = split_endpoint(&endpoint, 0)?;
    let mut profile = default_profile(
        Protocol::Wireguard,
        &name.unwrap_or_else(|| "WireGuard".into()),
    );
    profile.address = address;
    profile.port = port;
    profile.wireguard = Some(wireguard_profile_from_ini(
        &interface,
        peer,
        secret_key,
        public_key,
        endpoint,
    )?);
    Ok(profile)
}

/// Parses one share link into its structured form.
pub fn parse_link(raw: &str) -> Result<ParsedProfile, ParseError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(ParseError::Syntax("empty profile".into()));
    }
    if raw.contains("[Interface]") && raw.contains("[Peer]") {
        let (interface, peers) = wg_fields(raw)?;
        let secret_key = wg_one(&interface, "privatekey");
        if secret_key.is_empty() {
            return Err(ParseError::Field("privatekey", "missing".into()));
        }
        let peer = &peers[0];
        let public_key = wg_one(peer, "publickey");
        let endpoint = wg_one(peer, "endpoint");
        if public_key.is_empty() || endpoint.is_empty() {
            return Err(ParseError::Syntax("WireGuard peer needs PublicKey and Endpoint".into()));
        }
        let (address, port) = split_endpoint(&endpoint, 0)?;
        let mut profile = default_profile(Protocol::Wireguard, "WireGuard");
        profile.address = address;
        profile.port = port;
        profile.wireguard = Some(wireguard_profile_from_ini(
            &interface,
            peer,
            secret_key,
            public_key,
            endpoint,
        )?);
        return Ok(profile);
    }
    let (scheme, body) = raw
        .split_once("://")
        .ok_or_else(|| ParseError::Syntax("missing :// separator".into()))?;
    let (body, fragment) = match body.split_once('#') {
        Some((body, name)) => (body, Some(name)),
        None => (body, None),
    };
    let name = fragment.map(decode_text);
    match scheme.to_ascii_lowercase().as_str() {
        "vless" => parse_vless(body, name),
        "vmess" => parse_vmess(body, fragment),
        "trojan" => parse_trojan(body, name),
        "ss" => parse_shadowsocks(body, name),
        "ssr" => Err(ParseError::Unsupported("ShadowsocksR is not supported".into())),
        "socks" | "socks5" | "socks5h" => parse_socks(body, name),
        "http" => parse_http(body, name, false),
        "https" => parse_http(body, name, true),
        "hysteria" | "hysteria2" | "hy2" => parse_hysteria(body, name),
        "tuic" | "tuic5" => parse_tuic(body, name),
        "anytls" => parse_anytls(body, name),
        "wireguard" | "wg" | "awg" | "amneziawg" => parse_wireguard(body, name),
        other => Err(ParseError::Unsupported(other.to_string())),
    }
}

const NAME_ALIASES: &[(&str, &str)] = &[
    ("россия", "RU"),
    ("russia", "RU"),
    ("сша", "US"),
    ("usa", "US"),
    ("united states", "US"),
    ("great britain", "GB"),
    ("united kingdom", "GB"),
    ("uk", "GB"),
    ("германия", "DE"),
    ("germany", "DE"),
    ("france", "FR"),
    ("франция", "FR"),
    ("netherlands", "NL"),
    ("нидерланды", "NL"),
    ("japan", "JP"),
    ("япония", "JP"),
    ("singapore", "SG"),
    ("сингапур", "SG"),
    ("china", "CN"),
    ("китай", "CN"),
    ("turkey", "TR"),
    ("турция", "TR"),
    ("india", "IN"),
    ("индия", "IN"),
    ("canada", "CA"),
    ("канада", "CA"),
];

fn flag_letter(ch: char) -> Option<char> {
    let code = ch as u32;
    if (0x1F1E6..=0x1F1FF).contains(&code) {
        char::from_u32(code - 0x1F1E6 + b'A' as u32)
    } else {
        None
    }
}

fn code_info(code: &str) -> Option<(String, String)> {
    if code == "EU" {
        return Some(("EU".to_string(), "European Union".to_string()));
    }
    let info = country_info(code)?;
    Some((code.to_string(), info.name.clone()))
}

/// Guesses the country from a profile name: emoji flags, `[RU]`-style codes,
/// standalone two-letter codes or a (English/Russian) country name.
pub fn country_from_name(name: &str) -> Option<(String, String)> {
    let chars: Vec<char> = name.chars().collect();
    for index in 0..chars.len() {
        if let Some(first) = flag_letter(chars[index]) {
            if let Some(second) = chars.get(index + 1).and_then(|ch| flag_letter(*ch)) {
                let code = format!("{first}{second}");
                if let Some(found) = code_info(&code) {
                    return Some(found);
                }
            }
        }
    }

    let lower = name.to_ascii_lowercase();
    for (alias, code) in NAME_ALIASES {
        if lower.contains(alias) {
            if let Some(found) = code_info(code) {
                return Some(found);
            }
        }
    }

    let tokens: Vec<&str> = name
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
        .collect();
    for token in tokens {
        if token.len() == 2 && token.bytes().all(|byte| byte.is_ascii_alphabetic()) {
            if let Some(found) = code_info(&token.to_ascii_uppercase()) {
                return Some(found);
            }
        }
    }
    None
}

/// Resolves an address or IP literal to deduplicated IPs, preferring IPv4 first.
pub(crate) fn resolve_ips(address: &str) -> Vec<IpAddr> {
    let clean = address.trim().trim_start_matches('[').trim_end_matches(']');
    if clean.is_empty() {
        return Vec::new();
    }
    if let Ok(ip) = clean.parse::<IpAddr>() {
        return vec![ip];
    }
    use std::net::ToSocketAddrs;
    let Ok(addrs) = (clean, 0).to_socket_addrs() else {
        return Vec::new();
    };
    let mut v4 = Vec::new();
    let mut v6 = Vec::new();
    for sa in addrs {
        let ip = sa.ip();
        match ip {
            IpAddr::V4(_) if !v4.contains(&ip) => v4.push(ip),
            IpAddr::V6(_) if !v6.contains(&ip) => v6.push(ip),
            _ => {}
        }
    }
    v4.extend(v6);
    v4
}

/// Checks whether `(lat, lon)` matches a known fallback country center rather than a city.
pub(crate) fn is_country_center_coords(country_code: &str, lat: f64, lon: f64) -> bool {
    if country_code == "EU" {
        return (lat - 50.85).abs() < 0.05 && (lon - 4.35).abs() < 0.05;
    }
    if let Some(info) = country_info(country_code) {
        return (lat - info.center.latitude).abs() < 0.05
            && (lon - info.center.longitude).abs() < 0.05;
    }
    false
}

/// Looks up the country of a node by its IP address or hostname using the GeoIP database.
pub fn country_from_address(address: &str, geoip: &GeoIp) -> Option<(String, String)> {
    for ip in resolve_ips(address) {
        let Ok(location) = geoip.get_location(ip) else {
            continue;
        };
        if location.country.code.is_empty() || location.country.code == "__" {
            continue;
        }
        let name = country_info(&location.country.code)
            .map(|info| info.name.clone())
            .unwrap_or_else(|| location.country.name.clone());
        return Some((location.country.code, name));
    }
    None
}

/// Deterministic short ID of a node within a subscription.
pub fn node_id(subscription_id: &str, raw: &str) -> String {
    let mut hasher = DefaultHasher::new();
    subscription_id.hash(&mut hasher);
    raw.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// Resolves country code, name, and coordinates for a node. When `prefer_geoip`
/// is true (used by manual geo refresh), an IP/GeoIP match overrides name-based
/// guesses; otherwise name hints take precedence and GeoIP fills gaps/coordinates.
pub fn resolve_node_geolocation(
    name: &str,
    address: &str,
    geoip: Option<&GeoIp>,
    prefer_geoip: bool,
) -> (String, String, Option<f64>, Option<f64>) {
    let (mut country_code, mut country_name) = country_from_name(name).unwrap_or_default();
    let mut latitude = None;
    let mut longitude = None;

    if let Some(geoip) = geoip {
        for ip in resolve_ips(address) {
            let Ok(location) = geoip.get_location(ip) else {
                continue;
            };
            let valid_cc = !location.country.code.is_empty() && location.country.code != "__";
            if valid_cc && (prefer_geoip || country_code.is_empty()) {
                country_code = location.country.code.clone();
                country_name = country_info(&location.country.code)
                    .map(|info| info.name.clone())
                    .unwrap_or_else(|| location.country.name.clone());
            }
            if location.coordinates.latitude != 0.0 || location.coordinates.longitude != 0.0 {
                latitude = Some(location.coordinates.latitude);
                longitude = Some(location.coordinates.longitude);
            }
            if valid_cc || latitude.is_some() {
                break;
            }
        }
    }

    if latitude.is_none() && !country_code.is_empty() {
        if country_code == "EU" {
            latitude = Some(50.85);
            longitude = Some(4.35);
        } else if let Some(info) = country_info(&country_code) {
            if info.center.latitude != 0.0 || info.center.longitude != 0.0 {
                latitude = Some(info.center.latitude);
                longitude = Some(info.center.longitude);
            }
        }
    }

    (country_code, country_name, latitude, longitude)
}

/// Parses one profile into a UI-ready node. The country is taken from the
/// profile name first, then from `pm_geoip` (resolving DNS if necessary).
/// Coordinates (latitude/longitude) are populated so nodes render accurately on the world map.
pub fn parse_profile(
    raw: &str,
    subscription_id: &str,
    geoip: Option<&GeoIp>,
) -> Result<XrayNode, ParseError> {
    let parsed = parse_link(raw)?;
    let (country_code, country_name, latitude, longitude) =
        resolve_node_geolocation(&parsed.name, &parsed.address, geoip, false);

    Ok(XrayNode {
        id: node_id(subscription_id, raw),
        subscription_id: subscription_id.to_string(),
        name: parsed.name,
        country_code,
        country_name,
        latitude,
        longitude,
        protocol: parsed.protocol,
        address: parsed.address,
        port: parsed.port,
        raw_config: raw.to_string(),
        routing_rules: Vec::new(),
        rule_preset: String::new(),
        ignore_lan: false,
    })
}

fn percent_encode(input: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => {
                let _ = write!(out, "%{:02X}", b);
            }
        }
    }
    out
}

fn format_host_port(address: &str, port: u16) -> String {
    if address.contains(':') && !address.starts_with('[') {
        format!("[{address}]:{port}")
    } else {
        format!("{address}:{port}")
    }
}

/// Serializes an edited [`ParsedProfile`] back into a canonical Xray share link.
pub fn encode_share_link(p: &ParsedProfile) -> String {
    let endpoint = format_host_port(&p.address, p.port);
    let frag = if p.name.is_empty() {
        String::new()
    } else {
        format!("#{}", percent_encode(&p.name))
    };

    let push_common_params = |params: &mut Vec<String>| {
        if !p.network.is_empty() && p.network != "raw" && p.network != "tcp" {
            params.push(format!("type={}", percent_encode(&p.network)));
        }
        if !p.security.is_empty() && p.security != "none" {
            params.push(format!("security={}", percent_encode(&p.security)));
        }
        if !p.sni.is_empty() {
            params.push(format!("sni={}", percent_encode(&p.sni)));
        }
        if !p.host.is_empty() {
            params.push(format!("host={}", percent_encode(&p.host)));
        }
        if !p.path.is_empty() {
            params.push(format!("path={}", percent_encode(&p.path)));
        }
        if !p.fingerprint.is_empty() {
            params.push(format!("fp={}", percent_encode(&p.fingerprint)));
        }
        if !p.flow.is_empty() {
            params.push(format!("flow={}", percent_encode(&p.flow)));
        }
        if !p.alpn.is_empty() {
            params.push(format!("alpn={}", percent_encode(&p.alpn.join(","))));
        }
        if !p.service_name.is_empty() {
            params.push(format!("serviceName={}", percent_encode(&p.service_name)));
        }
        if !p.header_type.is_empty() {
            params.push(format!("headerType={}", percent_encode(&p.header_type)));
        }
        if !p.reality_public_key.is_empty() {
            params.push(format!("pbk={}", percent_encode(&p.reality_public_key)));
        }
        if !p.reality_short_id.is_empty() {
            params.push(format!("sid={}", percent_encode(&p.reality_short_id)));
        }
        if !p.reality_spider_x.is_empty() {
            params.push(format!("spx={}", percent_encode(&p.reality_spider_x)));
        }
        if !p.xhttp_mode.is_empty() {
            params.push(format!("mode={}", percent_encode(&p.xhttp_mode)));
        }
        if !p.xhttp_extra.is_empty() {
            params.push(format!("extra={}", percent_encode(&p.xhttp_extra)));
        }
        if p.grpc_multi_mode {
            params.push("multiMode=true".to_string());
        }
        if !p.grpc_authority.is_empty() {
            params.push(format!("authority={}", percent_encode(&p.grpc_authority)));
        }
        if !p.kcp_seed.is_empty() {
            params.push(format!("seed={}", percent_encode(&p.kcp_seed)));
        }
        if p.ws_heartbeat_period > 0 {
            params.push(format!("heartbeat={}", p.ws_heartbeat_period));
        }
        if !p.pinned_peer_cert.is_empty() {
            params.push(format!("pcs={}", percent_encode(&p.pinned_peer_cert)));
        }
        if !p.verify_peer_cert_by_name.is_empty() {
            params.push(format!("vcn={}", percent_encode(&p.verify_peer_cert_by_name)));
        }
        if !p.ech_config_list.is_empty() {
            params.push(format!("ech={}", percent_encode(&p.ech_config_list)));
        }
        if p.mux_enabled {
            params.push("mux=1".to_string());
            if p.mux_concurrency > 0 {
                params.push(format!("muxConcurrency={}", p.mux_concurrency));
            }
        }
        if p.fragment_enabled {
            params.push("frag=1".to_string());
        }
        if p.tcp_fast_open {
            params.push("tfo=1".to_string());
        }
        if p.tcp_keep_alive_interval > 0 {
            params.push(format!("keepalive={}", p.tcp_keep_alive_interval));
        }
        if !p.headers.is_empty() {
            let map: BTreeMap<&str, &str> = p.headers.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            if let Ok(json_str) = serde_json::to_string(&map) {
                params.push(format!("headers={}", percent_encode(&json_str)));
            }
        }
    };

    match p.protocol {
        Protocol::Vless => {
            let mut params = Vec::new();
            if !p.encryption.is_empty() {
                params.push(format!("encryption={}", percent_encode(&p.encryption)));
            }
            push_common_params(&mut params);
            let q = if params.is_empty() { String::new() } else { format!("?{}", params.join("&")) };
            format!("vless://{}@{endpoint}{q}{frag}", percent_encode(&p.credential))
        }
        Protocol::Trojan => {
            let mut params = Vec::new();
            push_common_params(&mut params);
            let q = if params.is_empty() { String::new() } else { format!("?{}", params.join("&")) };
            let pass = if p.password.is_empty() { &p.credential } else { &p.password };
            format!("trojan://{}@{endpoint}{q}{frag}", percent_encode(pass))
        }
        Protocol::Vmess => {
            let mut obj = serde_json::json!({
                "v": "2",
                "ps": p.name,
                "add": p.address,
                "port": p.port.to_string(),
                "id": p.credential,
                "aid": "0",
                "scy": if p.method.is_empty() { "auto" } else { p.method.as_str() },
                "net": if p.network == "raw" { "tcp" } else { p.network.as_str() },
                "type": if p.header_type.is_empty() { "none" } else { p.header_type.as_str() },
                "host": p.host,
                "path": p.path,
                "tls": if p.security == "tls" { "tls" } else { "" },
                "sni": p.sni,
                "alpn": p.alpn.join(","),
                "fp": p.fingerprint,
                "serviceName": p.service_name,
            });
            if let Some(m) = obj.as_object_mut() {
                if !p.xhttp_mode.is_empty() { m.insert("mode".into(), serde_json::Value::String(p.xhttp_mode.clone())); }
                if !p.xhttp_extra.is_empty() { m.insert("extra".into(), serde_json::Value::String(p.xhttp_extra.clone())); }
                if !p.grpc_authority.is_empty() { m.insert("authority".into(), serde_json::Value::String(p.grpc_authority.clone())); }
                if !p.kcp_seed.is_empty() { m.insert("seed".into(), serde_json::Value::String(p.kcp_seed.clone())); }
                if p.grpc_multi_mode { m.insert("multiMode".into(), serde_json::Value::String("true".into())); }
                if !p.pinned_peer_cert.is_empty() { m.insert("pcs".into(), serde_json::Value::String(p.pinned_peer_cert.clone())); }
                if !p.verify_peer_cert_by_name.is_empty() { m.insert("vcn".into(), serde_json::Value::String(p.verify_peer_cert_by_name.clone())); }
                if !p.ech_config_list.is_empty() { m.insert("ech".into(), serde_json::Value::String(p.ech_config_list.clone())); }
                if p.mux_enabled {
                    m.insert("mux".into(), serde_json::Value::String("1".into()));
                    if p.mux_concurrency > 0 {
                        m.insert("muxConcurrency".into(), serde_json::Value::String(p.mux_concurrency.to_string()));
                    }
                }
                if p.fragment_enabled { m.insert("frag".into(), serde_json::Value::String("1".into())); }
                if p.tcp_fast_open { m.insert("tfo".into(), serde_json::Value::String("1".into())); }
                if p.ws_heartbeat_period > 0 {
                    m.insert(
                        "heartbeat".into(),
                        serde_json::Value::String(p.ws_heartbeat_period.to_string()),
                    );
                }
            }
            format!("vmess://{}", STANDARD.encode(obj.to_string().as_bytes()))
        }
        Protocol::Shadowsocks => {
            let raw_auth = format!("{}:{}", p.method, p.password);
            let b64 = URL_SAFE_NO_PAD.encode(raw_auth.as_bytes());
            let mut params = Vec::new();
            if !p.plugin.is_empty() {
                let plug = if p.plugin_opts.is_empty() {
                    p.plugin.clone()
                } else {
                    format!("{};{}", p.plugin, p.plugin_opts)
                };
                params.push(format!("plugin={}", percent_encode(&plug)));
            }
            let q = if params.is_empty() { String::new() } else { format!("?{}", params.join("&")) };
            format!("ss://{b64}@{endpoint}{q}{frag}")
        }
        Protocol::Socks | Protocol::Http => {
            let scheme = if p.protocol == Protocol::Socks {
                "socks"
            } else if p.security.eq_ignore_ascii_case("tls") {
                "https"
            } else {
                "http"
            };
            let auth = if !p.credential.is_empty() {
                if p.password.is_empty() {
                    format!("{}@", percent_encode(&p.credential))
                } else {
                    format!("{}:{}@", percent_encode(&p.credential), percent_encode(&p.password))
                }
            } else {
                String::new()
            };
            format!("{scheme}://{auth}{endpoint}{frag}")
        }
        Protocol::Hysteria2 => {
            let mut params = Vec::new();
            if !p.sni.is_empty() {
                params.push(format!("sni={}", percent_encode(&p.sni)));
            }
            if !p.fingerprint.is_empty() {
                params.push(format!("fp={}", percent_encode(&p.fingerprint)));
            }
            if !p.hy_pin.is_empty() {
                params.push(format!("pinSHA256={}", percent_encode(&p.hy_pin)));
            }
            if !p.hy_obfs.is_empty() {
                params.push(format!("obfs={}", percent_encode(&p.hy_obfs)));
            }
            if !p.hy_obfs_password.is_empty() {
                params.push(format!("obfs-password={}", percent_encode(&p.hy_obfs_password)));
            }
            if !p.hy_mport.is_empty() {
                params.push(format!("mport={}", percent_encode(&p.hy_mport)));
            }
            let q = if params.is_empty() { String::new() } else { format!("?{}", params.join("&")) };
            format!("hysteria2://{}@{endpoint}{q}{frag}", percent_encode(&p.credential))
        }
        Protocol::Tuic => {
            let mut params = Vec::new();
            if !p.sni.is_empty() {
                params.push(format!("sni={}", percent_encode(&p.sni)));
            }
            if !p.alpn.is_empty() {
                params.push(format!("alpn={}", percent_encode(&p.alpn.join(","))));
            }
            if !p.tuic_udp_relay_mode.is_empty() {
                params.push(format!("udp_relay_mode={}", percent_encode(&p.tuic_udp_relay_mode)));
            }
            if p.allow_insecure {
                params.push("allow_insecure=1".to_string());
            }
            let q = if params.is_empty() { String::new() } else { format!("?{}", params.join("&")) };
            format!(
                "tuic://{}:{}@{endpoint}{q}{frag}",
                percent_encode(&p.credential),
                percent_encode(&p.password)
            )
        }
        Protocol::AnyTls => {
            let mut params = Vec::new();
            if !p.sni.is_empty() {
                params.push(format!("sni={}", percent_encode(&p.sni)));
            }
            if !p.fingerprint.is_empty() {
                params.push(format!("fp={}", percent_encode(&p.fingerprint)));
            }
            if !p.alpn.is_empty() {
                params.push(format!("alpn={}", percent_encode(&p.alpn.join(","))));
            }
            if p.security == "reality" {
                params.push("security=reality".to_string());
                if !p.reality_public_key.is_empty() {
                    params.push(format!("pbk={}", percent_encode(&p.reality_public_key)));
                }
                if !p.reality_short_id.is_empty() {
                    params.push(format!("sid={}", percent_encode(&p.reality_short_id)));
                }
            }
            if p.allow_insecure {
                params.push("insecure=1".to_string());
            }
            let q = if params.is_empty() { String::new() } else { format!("?{}", params.join("&")) };
            format!("anytls://{}@{endpoint}{q}{frag}", percent_encode(&p.password))
        }
        Protocol::Wireguard => {
            let wg = p.wireguard.clone().unwrap_or_default();
            let mut conf = String::from("[Interface]\n");
            if !wg.secret_key.is_empty() {
                conf.push_str(&format!("PrivateKey = {}\n", wg.secret_key));
            }
            if !wg.addresses.is_empty() {
                conf.push_str(&format!("Address = {}\n", wg.addresses.join(", ")));
            }
            if !wg.dns.is_empty() {
                conf.push_str(&format!("DNS = {}\n", wg.dns.join(", ")));
            }
            if wg.mtu > 0 {
                conf.push_str(&format!("MTU = {}\n", wg.mtu));
            }
            for (k, v) in [
                ("Jc", wg.jc),
                ("Jmin", wg.jmin),
                ("Jmax", wg.jmax),
                ("S1", wg.s1),
                ("S2", wg.s2),
                ("S3", wg.s3),
                ("S4", wg.s4),
            ] {
                if v > 0 {
                    conf.push_str(&format!("{k} = {v}\n"));
                }
            }
            for (k, v) in [
                ("H1", &wg.h1),
                ("H2", &wg.h2),
                ("H3", &wg.h3),
                ("H4", &wg.h4),
                ("I1", &wg.i1),
                ("I2", &wg.i2),
                ("I3", &wg.i3),
                ("I4", &wg.i4),
                ("I5", &wg.i5),
            ] {
                if !v.is_empty() {
                    conf.push_str(&format!("{k} = {v}\n"));
                }
            }
            conf.push_str("[Peer]\n");
            if !wg.public_key.is_empty() {
                conf.push_str(&format!("PublicKey = {}\n", wg.public_key));
            }
            if !wg.pre_shared_key.is_empty() {
                conf.push_str(&format!("PresharedKey = {}\n", wg.pre_shared_key));
            }
            conf.push_str(&format!("Endpoint = {endpoint}\n"));
            if !wg.allowed_ips.is_empty() {
                conf.push_str(&format!("AllowedIPs = {}\n", wg.allowed_ips.join(", ")));
            }
            if wg.keep_alive > 0 {
                conf.push_str(&format!("PersistentKeepalive = {}\n", wg.keep_alive));
            }
            format!("wireguard://{}{frag}", STANDARD.encode(conf.as_bytes()))
        }
        Protocol::Unknown => format!("{}@{endpoint}{frag}", percent_encode(&p.credential)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_percent_and_base64_names() {
        assert_eq!(decode_text("Russia%20%231"), "Russia #1");
        assert_eq!(decode_text("REUtRlJBLTAx"), "DE-FRA-01");
    }

    #[test]
    fn detects_country_flags_and_codes() {
        assert_eq!(country_from_name("Node \u{1F1E9}\u{1F1EA} 01"), Some(("DE".into(), country_info("DE").unwrap().name.clone())));
        assert_eq!(country_from_name("[RU] Moscow"), Some(("RU".into(), country_info("RU").unwrap().name.clone())));
        assert_eq!(country_from_name("Frankfurt, Germany #2"), Some(("DE".into(), country_info("DE").unwrap().name.clone())));
    }

    #[test]
    fn http_tls_roundtrip_and_plain_username_credentials() {
        let parsed = parse_link("https://user@proxy.example:443#HTTPSProxy")
            .expect("parse https proxy");
        assert_eq!(parsed.security, "tls");
        assert_eq!(parsed.credential, "user");
        assert_eq!(parsed.password, "");

        let link = encode_share_link(&parsed);
        assert!(link.starts_with("https://user@proxy.example:443"), "{link}");
        let reparsed = parse_link(&link).expect("reparse https proxy");
        assert_eq!(reparsed.security, "tls");
        assert_eq!(reparsed.credential, "user");
    }

    #[test]
    fn percent_decode_and_ipv6_authority_reject_malformed_inputs() {
        assert_eq!(percent_decode("a%+5b"), "a% 5b");
        assert_eq!(percent_decode("%2B5"), "+5");
        assert!(split_endpoint("[2001:db8::1]garbage", 443).is_err());
        assert!(split_hysteria_endpoint("[2001:db8::1]garbage").is_err());
    }
}
