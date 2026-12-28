//! Subscription storage, HTTP fetching and payload decoding.

use std::collections::hash_map::DefaultHasher;
use std::collections::HashSet;
use std::fmt::Write;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::sync::Arc;

use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine;
use pm_database::{DatabaseInfo, Databases, Interface, Key, Meta, Options, Query, Record};
use pm_geoip::GeoIp;
use sha2::{Digest, Sha256};

use crate::config::is_safe_node_id;
use crate::model::{AddSubscriptionRequest, Subscription, UpdateSubscriptionRequest, XrayNode};
use crate::parser::{node_id, parse_profile, percent_decode};
use crate::{Error, Result};

/// Name of the database holding subscriptions, parsed nodes and the active node.
pub const XRAY_DB: &str = "xray";
const SUBSCRIPTION_PREFIX: &str = "subscription:";
const NODE_PREFIX: &str = "node:";
const ACTIVE_KEY: &str = "active";
const LAST_NODE_KEY: &str = "last_node";

const USER_AGENTS: &[&str] = &[
    "v2rayN/6.40",
    "sing-box/1.9.0",
    "ClashMeta/1.18.0",
    "NekoBox/1.3.0",
    "Portmaster Xray",
];

const KNOWN_SCHEMES: &[&str] = &[
    "vless://",
    "hysteria2://",
    "hysteria://",
    "hy2://",
    "trojan://",
    "ss://",
    "ssr://",
    "vmess://",
    "wireguard://",
    "wg://",
    "awg://",
    "amneziawg://",
    "socks5://",
    "socks://",
    "tuic://",
    "anytls://",
    "https://",
    "http://",
];

fn deterministic_hwid(url: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"hwid_salt:");
    hasher.update(url.as_bytes());
    let result = hasher.finalize();
    hex::encode(&result[..16])
}

/// Generates a random 32-character hex HWID using OS-seeded `RandomState` + timestamp.
pub fn generate_random_hwid() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::BuildHasher;
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(1);

    let mut hasher = Sha256::new();
    for _ in 0..4 {
        let state = RandomState::new();
        let mut h = state.build_hasher();
        h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
        hasher.update(h.finish().to_le_bytes());
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    hasher.update(nanos.to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    hex::encode(&hasher.finalize()[..16])
}

fn encode_wg_list_param(val: Option<&serde_json::Value>, key: &str, params: &mut Vec<String>) {
    let Some(val) = val else { return };
    if let Some(arr) = val.as_array() {
        let items: Vec<&str> = arr.iter().filter_map(|v| v.as_str()).filter(|s| !s.is_empty()).collect();
        if !items.is_empty() {
            params.push(format!("{key}={}", url_encode(&items.join(","))));
        }
    } else if let Some(s) = val.as_str().filter(|s| !s.is_empty()) {
        params.push(format!("{key}={}", url_encode(s)));
    }
}

fn format_wireguard_link(
    priv_key: &str,
    endpoint: &str,
    params: &[String],
    tag: &str,
) -> String {
    format!(
        "wireguard://{}@{endpoint}?{}#{}",
        url_encode(priv_key),
        params.join("&"),
        url_encode(tag)
    )
}

fn url_encode(input: &str) -> String {
    let mut encoded = String::with_capacity(input.len());
    for b in input.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(b as char);
            }
            _ => {
                let _ = write!(encoded, "%{:02X}", b);
            }
        }
    }
    encoded
}

fn id_for(url: &str) -> String {
    let mut hasher = DefaultHasher::new();
    url.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// Database-local key of a subscription record (without the `db:` prefix).
fn subscription_key(id: &str) -> String {
    format!("{SUBSCRIPTION_PREFIX}{id}")
}

/// Database-local key of a node record.
fn node_key(subscription_id: &str, node_id: &str) -> String {
    format!("{NODE_PREFIX}{subscription_id}:{node_id}")
}

fn full_key(local: &str) -> String {
    format!("{XRAY_DB}:{local}")
}

/// Abstraction over HTTP fetching, so refresh can be tested offline.
pub trait SubscriptionFetcher: Send + Sync {
    fn fetch(&self, url: &str) -> std::result::Result<String, String>;

    fn fetch_with_hwid(
        &self,
        url: &str,
        _hwid: Option<&str>,
    ) -> std::result::Result<String, String> {
        self.fetch(url)
    }
}

/// Blocking HTTPS client based on `ureq`, the client already used by the
/// update module. API handlers are synchronous, so a blocking client avoids
/// nesting a Tokio runtime inside the core server.
pub struct HttpFetcher {
    agent: ureq::Agent,
}

impl Default for HttpFetcher {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpFetcher {
    pub fn new() -> Self {
        let cfg = ureq::Agent::config_builder()
            .timeout_connect(Some(std::time::Duration::from_secs(15)))
            .timeout_global(Some(std::time::Duration::from_secs(60)))
            .build();
        HttpFetcher {
            agent: ureq::Agent::new_with_config(cfg),
        }
    }
}

/// Extracts per-subscription request settings from the URL.
fn is_valid_header_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| matches!(b, b'!'..=b'~') && b != b':')
}

fn is_valid_header_value(value: &str) -> bool {
    !value.bytes().any(|b| matches!(b, b'\r' | b'\n' | b'\0'))
}

fn subscription_request(url: &str) -> (String, Vec<(String, String)>) {
    let url = url.split('#').next().unwrap_or(url);
    let mut headers = Vec::new();
    let (mut url, basic) = match url.split_once("://") {
        Some((scheme, rest)) => match rest.split_once('@') {
            Some((userinfo, endpoint))
                if !userinfo.contains(['/', '?', '#'])
                    && !endpoint.is_empty()
                    && userinfo.contains(':') =>
            {
                let credential = STANDARD.encode(percent_decode(userinfo).as_bytes());
                (
                    format!("{scheme}://{endpoint}"),
                    Some(("Authorization".to_string(), format!("Basic {credential}"))),
                )
            }
            _ => (url.to_string(), None),
        },
        None => (url.to_string(), None),
    };
    if let Some(header) = basic {
        headers.push(header);
    }
    if let Some((base, query)) = url.split_once('?') {
        let mut kept = Vec::new();
        for item in query.split('&') {
            if let Some((name, value)) = item.split_once('=') {
                if let Some(raw_header) = name.strip_prefix("header-") {
                    let header_name = percent_decode(raw_header);
                    let header_value = percent_decode(value);
                    if is_valid_header_name(&header_name) && is_valid_header_value(&header_value) {
                        headers.push((header_name, header_value));
                    }
                    continue;
                }
            }
            kept.push(item);
        }
        url = if kept.is_empty() {
            base.to_string()
        } else {
            format!("{base}?{}", kept.join("&"))
        };
    }
    (url, headers)
}

impl SubscriptionFetcher for HttpFetcher {
    fn fetch(&self, url: &str) -> std::result::Result<String, String> {
        self.fetch_with_hwid(url, None)
    }

    fn fetch_with_hwid(
        &self,
        url: &str,
        custom_hwid: Option<&str>,
    ) -> std::result::Result<String, String> {
        let trimmed = url.trim();
        // If not an HTTP/HTTPS URL, it's a direct share link or local payload
        if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
            return Ok(trimmed.to_string());
        }

        let (target_url, headers) = subscription_request(trimmed);
        let hwid = custom_hwid
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| deterministic_hwid(&target_url));

        let mut last_error = String::new();
        for ua in USER_AGENTS {
            let mut request = self
                .agent
                .get(&target_url)
                .header("User-Agent", *ua)
                .header("Accept", "*/*")
                .header("Accept-Language", "ru,en;q=0.9")
                .header("x-hwid", &hwid)
                .header("x-device-os", if cfg!(windows) { "Windows" } else { "Linux" })
                .header("x-ver-os", if cfg!(windows) { "11" } else { "6.0" })
                .header("x-device-model", "Desktop");

            for (name, value) in &headers {
                request = request.header(name, value);
            }

            match request.call() {
                Ok(mut response) => {
                    const MAX_SUBSCRIPTION_SIZE: u64 = 16 * 1024 * 1024;
                    let mut data = Vec::new();
                    let mut reader = response
                        .body_mut()
                        .as_reader()
                        .take(MAX_SUBSCRIPTION_SIZE + 1);
                    if let Err(err) = reader.read_to_end(&mut data) {
                        last_error = format!("failed to read body: {err}");
                        continue;
                    }
                    if data.len() as u64 > MAX_SUBSCRIPTION_SIZE {
                        return Err("subscription is too large (over 16 MiB)".to_string());
                    }
                    return Ok(String::from_utf8_lossy(&data).into_owned());
                }
                Err(error) => {
                    last_error = format!("request failed with UA {ua}: {error}");
                }
            }
        }
        Err(last_error)
    }
}

fn extract_direct_links(text: &str, out: &mut Vec<String>, seen: &mut HashSet<String>) {
    if text.contains("[Interface]") && text.contains("[Peer]") {
        let b64 = URL_SAFE_NO_PAD.encode(text.as_bytes());
        let link = format!("wireguard://{b64}#WireGuard");
        if !seen.contains(&link) {
            seen.insert(link.clone());
            out.push(link);
        }
    }
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let mut matched_scheme = None;
        for scheme in KNOWN_SCHEMES {
            if bytes[i..].starts_with(scheme.as_bytes()) {
                matched_scheme = Some(*scheme);
                break;
            }
        }

        if let Some(scheme) = matched_scheme {
            let start = i;
            let mut end = start + scheme.len();
            while end < bytes.len() {
                let ch = bytes[end];
                if ch.is_ascii_whitespace()
                    || ch == b'"'
                    || ch == b'\''
                    || ch == b'`'
                    || ch == b'<'
                    || ch == b'>'
                    || ch == b'{'
                    || ch == b'}'
                    || ch == b'\\'
                {
                    break;
                }
                end += 1;
            }

            // Ensure start and end are on valid UTF-8 character boundaries
            while end > start && !text.is_char_boundary(end) {
                end -= 1;
            }

            let mut link = &text[start..end];
            while link.ends_with(',') || link.ends_with(';') || link.ends_with('.') || link.ends_with(')') {
                link = &link[..link.len() - 1];
            }

            if link.len() > scheme.len() && !seen.contains(link) {
                seen.insert(link.to_string());
                out.push(link.to_string());
            }
            i = end.max(start + scheme.len());
            while i < bytes.len() && !text.is_char_boundary(i) {
                i += 1;
            }
        } else {
            i += 1;
            while i < bytes.len() && !text.is_char_boundary(i) {
                i += 1;
            }
        }
    }
}

fn extract_from_json(text: &str, out: &mut Vec<String>, seen: &mut HashSet<String>) {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(text) else {
        return;
    };
    parse_json_value(&val, out, seen);
}

fn parse_json_value(val: &serde_json::Value, out: &mut Vec<String>, seen: &mut HashSet<String>) {
    if let Some(arr) = val.as_array() {
        for item in arr {
            parse_json_value(item, out, seen);
        }
        return;
    }

    let Some(obj) = val.as_object() else {
        return;
    };

    let remarks = obj.get("remarks").and_then(|v| v.as_str()).unwrap_or("");

    if let Some(outbounds) = obj.get("outbounds").and_then(|v| v.as_array()) {
        for ob in outbounds {
            parse_outbound_object(ob, remarks, out, seen);
        }
    }
    if let Some(outbound) = obj.get("outbound") {
        parse_outbound_object(outbound, remarks, out, seen);
    }
}

fn append_wireguard_amnezia_params(obj: &serde_json::Value, params: &mut Vec<String>) {
    let amnezia = obj.get("amnezia").unwrap_or(obj);
    for k in [
        "jc", "jmin", "jmax", "s1", "s2", "s3", "s4", "h1", "h2", "h3", "h4", "i1", "i2", "i3",
        "i4", "i5",
    ] {
        if let Some(val) = amnezia.get(k) {
            let s = match val {
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Number(n) => n.to_string(),
                _ => continue,
            };
            if !s.is_empty() && s != "0" {
                params.push(format!("{k}={}", url_encode(&s)));
            }
        }
    }
}

fn parse_outbound_object(
    ob: &serde_json::Value,
    parent_remarks: &str,
    out: &mut Vec<String>,
    seen: &mut HashSet<String>,
) {
    let Some(ob_map) = ob.as_object() else { return; };
    let tag = ob_map
        .get("tag")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(parent_remarks);

    // 1. Sing-box outbound (field `type`)
    if let Some(ob_type) = ob_map.get("type").and_then(|v| v.as_str()) {
        let server = ob_map.get("server").and_then(|v| v.as_str()).unwrap_or_default();
        let port = ob_map.get("server_port").and_then(|v| v.as_u64()).unwrap_or(443);
        if server.is_empty() || server == "0.0.0.0" {
            return;
        }
        let final_tag = if tag.is_empty() { server } else { tag };

        match ob_type {
            "vless" => {
                let uuid = ob_map.get("uuid").and_then(|v| v.as_str()).unwrap_or_default();
                if uuid.is_empty() || uuid == "00000000-0000-0000-0000-000000000000" {
                    return;
                }
                let mut params = Vec::new();
                params.push("encryption=none".to_string());
                if let Some(flow) = ob_map.get("flow").and_then(|v| v.as_str()) {
                    if !flow.is_empty() {
                        params.push(format!("flow={flow}"));
                    }
                }
                let transport = ob_map.get("transport");
                let net_type = transport
                    .and_then(|t| t.get("type"))
                    .or_else(|| ob_map.get("network"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("tcp");
                params.push(format!("type={net_type}"));
                if let Some(path) = transport.and_then(|t| t.get("path")).and_then(|v| v.as_str()) {
                    params.push(format!("path={}", url_encode(path)));
                }
                if let Some(host) = transport
                    .and_then(|t| t.get("host").or_else(|| t.get("headers").and_then(|h| h.get("Host"))))
                    .and_then(|v| v.as_str())
                {
                    params.push(format!("host={host}"));
                }

                let tls = ob_map.get("tls");
                if tls.and_then(|t| t.get("enabled")).and_then(|v| v.as_bool()).unwrap_or(false) {
                    let reality = tls.and_then(|t| t.get("reality"));
                    if reality.and_then(|r| r.get("enabled")).and_then(|v| v.as_bool()).unwrap_or(false) {
                        params.push("security=reality".to_string());
                        if let Some(pbk) = reality.and_then(|r| r.get("public_key")).and_then(|v| v.as_str()) {
                            params.push(format!("pbk={pbk}"));
                        }
                        if let Some(sid) = reality.and_then(|r| r.get("short_id")).and_then(|v| v.as_str()) {
                            params.push(format!("sid={sid}"));
                        }
                    } else {
                        params.push("security=tls".to_string());
                    }
                    if let Some(sni) = tls.and_then(|t| t.get("server_name")).and_then(|v| v.as_str()) {
                        params.push(format!("sni={sni}"));
                    }
                    if let Some(fp) = tls.and_then(|t| t.get("utls")).and_then(|u| u.get("fingerprint")).and_then(|v| v.as_str()) {
                        params.push(format!("fp={fp}"));
                    }
                } else {
                    params.push("security=none".to_string());
                }

                let query = params.join("&");
                let link = format!("vless://{uuid}@{server}:{port}?{query}#{}", url_encode(final_tag));
                if !seen.contains(&link) {
                    seen.insert(link.clone());
                    out.push(link);
                }
            }
            "hysteria2" | "hysteria" => {
                let auth = ob_map
                    .get("password")
                    .or_else(|| ob_map.get("auth_str"))
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                let tls = ob_map.get("tls");
                let sni = tls.and_then(|t| t.get("server_name")).and_then(|v| v.as_str()).unwrap_or(server);
                let mut q = vec![format!("sni={sni}")];
                if tls.and_then(|t| t.get("insecure")).and_then(|v| v.as_bool()).unwrap_or(false) {
                    q.push("insecure=1".to_string());
                }
                let auth_prefix = if auth.is_empty() { String::new() } else { format!("{auth}@") };
                let link = format!(
                    "hysteria2://{auth_prefix}{server}:{port}/?{}#{}",
                    q.join("&"),
                    url_encode(final_tag)
                );
                if !seen.contains(&link) {
                    seen.insert(link.clone());
                    out.push(link);
                }
            }
            "tuic" => {
                let uuid = ob_map.get("uuid").and_then(|v| v.as_str()).unwrap_or_default();
                let password = ob_map.get("password").and_then(|v| v.as_str()).unwrap_or_default();
                if uuid.is_empty() { return; }
                let tls = ob_map.get("tls");
                let sni = tls.and_then(|t| t.get("server_name")).and_then(|v| v.as_str()).unwrap_or(server);
                let mut q = vec![format!("sni={sni}")];
                if let Some(mode) = ob_map.get("udp_relay_mode").and_then(|v| v.as_str()) {
                    q.push(format!("udp_relay_mode={mode}"));
                }
                if tls.and_then(|t| t.get("insecure")).and_then(|v| v.as_bool()).unwrap_or(false) {
                    q.push("allow_insecure=1".to_string());
                }
                let link = format!("tuic://{uuid}:{password}@{server}:{port}?{}#{}", q.join("&"), url_encode(final_tag));
                if !seen.contains(&link) {
                    seen.insert(link.clone());
                    out.push(link);
                }
            }
            "anytls" => {
                let password = ob_map.get("password").and_then(|v| v.as_str()).unwrap_or_default();
                if password.is_empty() { return; }
                let tls = ob_map.get("tls");
                let sni = tls.and_then(|t| t.get("server_name")).and_then(|v| v.as_str()).unwrap_or(server);
                let mut q = vec![format!("sni={sni}")];
                if tls.and_then(|t| t.get("insecure")).and_then(|v| v.as_bool()).unwrap_or(false) {
                    q.push("insecure=1".to_string());
                }
                let link = format!("anytls://{password}@{server}:{port}?{}#{}", q.join("&"), url_encode(final_tag));
                if !seen.contains(&link) {
                    seen.insert(link.clone());
                    out.push(link);
                }
            }
            "trojan" => {
                let password = ob_map.get("password").and_then(|v| v.as_str()).unwrap_or_default();
                let sni = ob_map
                    .get("tls")
                    .and_then(|t| t.get("server_name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or(server);
                let link = format!(
                    "trojan://{password}@{server}:{port}?security=tls&sni={sni}#{}",
                    url_encode(final_tag)
                );
                if !seen.contains(&link) {
                    seen.insert(link.clone());
                    out.push(link);
                }
            }
            "shadowsocks" => {
                let method = ob_map.get("method").and_then(|v| v.as_str()).unwrap_or("aes-256-gcm");
                let password = ob_map.get("password").and_then(|v| v.as_str()).unwrap_or_default();
                let cred = STANDARD.encode(format!("{method}:{password}"));
                let link = format!("ss://{cred}@{server}:{port}#{}", url_encode(final_tag));
                if !seen.contains(&link) {
                    seen.insert(link.clone());
                    out.push(link);
                }
            }
            "wireguard" => {
                let priv_key = ob_map
                    .get("private_key")
                    .or_else(|| ob_map.get("secret_key"))
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                let pub_key = ob_map
                    .get("peer_public_key")
                    .or_else(|| ob_map.get("public_key"))
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                if !priv_key.is_empty() && !pub_key.is_empty() {
                    let mut params = Vec::new();
                    params.push(format!("publickey={}", url_encode(pub_key)));
                    if let Some(psk) = ob_map.get("pre_shared_key").or_else(|| ob_map.get("preshared_key")).and_then(|v| v.as_str()) {
                        if !psk.is_empty() {
                            params.push(format!("presharedkey={}", url_encode(psk)));
                        }
                    }
                    encode_wg_list_param(ob_map.get("local_address"), "address", &mut params);
                    encode_wg_list_param(ob_map.get("allowed_ips"), "allowedips", &mut params);
                    encode_wg_list_param(ob_map.get("dns"), "dns", &mut params);
                    if let Some(mtu) = ob_map.get("mtu").and_then(|v| v.as_u64()) {
                        if mtu > 0 {
                            params.push(format!("mtu={mtu}"));
                        }
                    }
                    if let Some(ka) = ob_map
                        .get("persistent_keepalive_interval")
                        .or_else(|| ob_map.get("keep_alive"))
                        .and_then(|v| v.as_u64())
                    {
                        if ka > 0 {
                            params.push(format!("keepalive={ka}"));
                        }
                    }
                    append_wireguard_amnezia_params(ob, &mut params);
                    let link = format_wireguard_link(
                        priv_key,
                        &format!("{server}:{port}"),
                        &params,
                        final_tag,
                    );
                    if !seen.contains(&link) {
                        seen.insert(link.clone());
                        out.push(link);
                    }
                }
            }
            _ => {}
        }
        return;
    }

    // 2. Xray / V2Ray outbound (field `protocol`)
    if let Some(proto) = ob_map.get("protocol").and_then(|v| v.as_str()) {
        let settings = ob_map.get("settings");
        let ss = ob_map.get("streamSettings");

        match proto {
            "vless" => {
                let vnext = settings.and_then(|s| s.get("vnext")).and_then(|v| v.as_array());
                if let Some(vnext) = vnext {
                    for vn in vnext {
                        let address = vn.get("address").and_then(|v| v.as_str()).unwrap_or_default();
                        let port = vn.get("port").and_then(|v| v.as_u64()).unwrap_or(443);
                        if address.is_empty() || address == "0.0.0.0" {
                            continue;
                        }
                        let final_tag = if tag.is_empty() { address } else { tag };
                        if let Some(users) = vn.get("users").and_then(|u| u.as_array()) {
                            for u in users {
                                let uuid = u.get("id").and_then(|v| v.as_str()).unwrap_or_default();
                                if uuid.is_empty() || uuid == "00000000-0000-0000-0000-000000000000" {
                                    continue;
                                }
                                let encryption = u.get("encryption").and_then(|v| v.as_str()).unwrap_or("none");
                                let network = ss.and_then(|s| s.get("network")).and_then(|v| v.as_str()).unwrap_or("tcp");
                                let security = ss.and_then(|s| s.get("security")).and_then(|v| v.as_str()).unwrap_or("none");

                                let mut params = Vec::new();
                                params.push(format!("encryption={encryption}"));
                                if let Some(flow) = u.get("flow").and_then(|v| v.as_str()) {
                                    if !flow.is_empty() {
                                        params.push(format!("flow={flow}"));
                                    }
                                }
                                params.push(format!("type={network}"));
                                params.push(format!("security={security}"));

                                if security == "reality" {
                                    if let Some(rs) = ss.and_then(|s| s.get("realitySettings")) {
                                        if let Some(sni) = rs.get("serverName").and_then(|v| v.as_str()) {
                                            params.push(format!("sni={sni}"));
                                        }
                                        if let Some(pbk) = rs.get("publicKey").and_then(|v| v.as_str()) {
                                            params.push(format!("pbk={pbk}"));
                                        }
                                        if let Some(sid) = rs.get("shortId").and_then(|v| v.as_str()) {
                                            params.push(format!("sid={sid}"));
                                        }
                                        if let Some(fp) = rs.get("fingerprint").and_then(|v| v.as_str()) {
                                            params.push(format!("fp={fp}"));
                                        }
                                        if let Some(spx) = rs.get("spiderX").and_then(|v| v.as_str()) {
                                            params.push(format!("spx={}", url_encode(spx)));
                                        }
                                    }
                                } else if security == "tls" {
                                    if let Some(ts) = ss.and_then(|s| s.get("tlsSettings")) {
                                        if let Some(sni) = ts.get("serverName").and_then(|v| v.as_str()) {
                                            params.push(format!("sni={sni}"));
                                        }
                                        if let Some(fp) = ts.get("fingerprint").and_then(|v| v.as_str()) {
                                            params.push(format!("fp={fp}"));
                                        }
                                        if let Some(pcs) = ts.get("pinnedPeerCertSha256").and_then(|v| v.as_str()) {
                                            params.push(format!("pcs={}", url_encode(pcs)));
                                        }
                                    }
                                }

                                if network == "ws" {
                                    if let Some(ws) = ss.and_then(|s| s.get("wsSettings")) {
                                        if let Some(path) = ws.get("path").and_then(|v| v.as_str()) {
                                            params.push(format!("path={}", url_encode(path)));
                                        }
                                        if let Some(host) = ws.get("host").and_then(|v| v.as_str())
                                            .or_else(|| ws.get("headers").and_then(|h| h.get("Host")).and_then(|v| v.as_str()))
                                        {
                                            params.push(format!("host={host}"));
                                        }
                                        if let Some(hb) = ws.get("heartbeatPeriod").and_then(|v| v.as_u64()) {
                                            params.push(format!("heartbeat={hb}"));
                                        }
                                    }
                                } else if network == "grpc" {
                                    if let Some(gs) = ss.and_then(|s| s.get("grpcSettings")) {
                                        if let Some(sn) = gs.get("serviceName").and_then(|v| v.as_str()) {
                                            params.push(format!("serviceName={sn}"));
                                        }
                                        if let Some(auth) = gs.get("authority").and_then(|v| v.as_str()) {
                                            params.push(format!("authority={}", url_encode(auth)));
                                        }
                                        if gs.get("multiMode").and_then(|v| v.as_bool()) == Some(true) {
                                            params.push("multiMode=true".to_string());
                                        }
                                    }
                                } else if network == "xhttp" || network == "splithttp" {
                                    if let Some(xs) = ss.and_then(|s| s.get("xhttpSettings")).or_else(|| ss.and_then(|s| s.get("splithttpSettings"))) {
                                        if let Some(path) = xs.get("path").and_then(|v| v.as_str()) {
                                            params.push(format!("path={}", url_encode(path)));
                                        }
                                        if let Some(host) = xs.get("host").and_then(|v| v.as_str()) {
                                            params.push(format!("host={}", url_encode(host)));
                                        }
                                        if let Some(mode) = xs.get("mode").and_then(|v| v.as_str()) {
                                            params.push(format!("mode={}", url_encode(mode)));
                                        }
                                    }
                                } else if network == "httpupgrade" {
                                    if let Some(hs) = ss.and_then(|s| s.get("httpupgradeSettings")) {
                                        if let Some(path) = hs.get("path").and_then(|v| v.as_str()) {
                                            params.push(format!("path={}", url_encode(path)));
                                        }
                                        if let Some(host) = hs.get("host").and_then(|v| v.as_str()) {
                                            params.push(format!("host={}", url_encode(host)));
                                        }
                                    }
                                } else if network == "kcp" || network == "mkcp" {
                                    if let Some(ks) = ss.and_then(|s| s.get("kcpSettings")) {
                                        if let Some(ht) = ks.get("header").and_then(|h| h.get("type")).and_then(|v| v.as_str()) {
                                            params.push(format!("headerType={ht}"));
                                        }
                                        if let Some(seed) = ks.get("seed").and_then(|v| v.as_str()) {
                                            params.push(format!("seed={}", url_encode(seed)));
                                        }
                                    }
                                }

                                append_wireguard_amnezia_params(ob, &mut params);
                    let query = params.join("&");
                                let link = format!("vless://{uuid}@{address}:{port}?{query}#{}", url_encode(final_tag));
                                if !seen.contains(&link) {
                                    seen.insert(link.clone());
                                    out.push(link);
                                }
                            }
                        }
                    }
                }
            }
            "hysteria" | "hysteria2" => {
                let address = settings.and_then(|s| s.get("address")).and_then(|v| v.as_str()).unwrap_or_default();
                let port = settings.and_then(|s| s.get("port")).and_then(|v| v.as_u64()).unwrap_or(443);
                if address.is_empty() || address == "0.0.0.0" {
                    return;
                }
                let auth = settings.and_then(|s| s.get("auth")).and_then(|v| v.as_str()).unwrap_or_default();
                let sni = ss
                    .and_then(|s| s.get("tlsSettings"))
                    .and_then(|t| t.get("serverName"))
                    .and_then(|v| v.as_str())
                    .unwrap_or(address);
                let final_tag = if tag.is_empty() { address } else { tag };
                let auth_prefix = if auth.is_empty() { String::new() } else { format!("{auth}@") };
                let link = format!("hysteria2://{auth_prefix}{address}:{port}/?sni={sni}#{}", url_encode(final_tag));
                if !seen.contains(&link) {
                    seen.insert(link.clone());
                    out.push(link);
                }
            }
            "tuic" => {
                let address = settings.and_then(|s| s.get("address")).and_then(|v| v.as_str()).unwrap_or_default();
                let port = settings.and_then(|s| s.get("port")).and_then(|v| v.as_u64()).unwrap_or(443);
                let uuid = settings.and_then(|s| s.get("uuid")).and_then(|v| v.as_str()).unwrap_or_default();
                let password = settings.and_then(|s| s.get("password")).and_then(|v| v.as_str()).unwrap_or_default();
                if address.is_empty() || uuid.is_empty() { return; }
                let sni = ss
                    .and_then(|s| s.get("tlsSettings"))
                    .and_then(|t| t.get("serverName"))
                    .and_then(|v| v.as_str())
                    .unwrap_or(address);
                let final_tag = if tag.is_empty() { address } else { tag };
                let link = format!("tuic://{uuid}:{password}@{address}:{port}?sni={sni}#{}", url_encode(final_tag));
                if !seen.contains(&link) {
                    seen.insert(link.clone());
                    out.push(link);
                }
            }
            "anytls" => {
                let address = settings.and_then(|s| s.get("address")).and_then(|v| v.as_str()).unwrap_or_default();
                let port = settings.and_then(|s| s.get("port")).and_then(|v| v.as_u64()).unwrap_or(443);
                let password = settings.and_then(|s| s.get("password")).and_then(|v| v.as_str()).unwrap_or_default();
                if address.is_empty() || password.is_empty() { return; }
                let sni = ss
                    .and_then(|s| s.get("tlsSettings"))
                    .and_then(|t| t.get("serverName"))
                    .and_then(|v| v.as_str())
                    .unwrap_or(address);
                let final_tag = if tag.is_empty() { address } else { tag };
                let link = format!("anytls://{password}@{address}:{port}?sni={sni}#{}", url_encode(final_tag));
                if !seen.contains(&link) {
                    seen.insert(link.clone());
                    out.push(link);
                }
            }
            "trojan" => {
                if let Some(servers) = settings.and_then(|s| s.get("servers")).and_then(|v| v.as_array()) {
                    for s in servers {
                        let address = s.get("address").and_then(|v| v.as_str()).unwrap_or_default();
                        let port = s.get("port").and_then(|v| v.as_u64()).unwrap_or(443);
                        let password = s.get("password").and_then(|v| v.as_str()).unwrap_or_default();
                        if address.is_empty() { continue; }
                        let final_tag = if tag.is_empty() { address } else { tag };
                        let sni = ss.and_then(|st| st.get("tlsSettings")).and_then(|t| t.get("serverName")).and_then(|v| v.as_str()).unwrap_or(address);
                        let link = format!("trojan://{password}@{address}:{port}?security=tls&sni={sni}#{}", url_encode(final_tag));
                        if !seen.contains(&link) {
                            seen.insert(link.clone());
                            out.push(link);
                        }
                    }
                }
            }
            "shadowsocks" => {
                if let Some(servers) = settings.and_then(|s| s.get("servers")).and_then(|v| v.as_array()) {
                    for s in servers {
                        let address = s.get("address").and_then(|v| v.as_str()).unwrap_or_default();
                        let port = s.get("port").and_then(|v| v.as_u64()).unwrap_or(8388);
                        let method = s.get("method").and_then(|v| v.as_str()).unwrap_or("aes-256-gcm");
                        let password = s.get("password").and_then(|v| v.as_str()).unwrap_or_default();
                        if address.is_empty() { continue; }
                        let final_tag = if tag.is_empty() { address } else { tag };
                        let cred = STANDARD.encode(format!("{method}:{password}"));
                        let link = format!("ss://{cred}@{address}:{port}#{}", url_encode(final_tag));
                        if !seen.contains(&link) {
                            seen.insert(link.clone());
                            out.push(link);
                        }
                    }
                }
            }
            "wireguard" => {
                let secret_key = settings.and_then(|s| s.get("secretKey")).and_then(|v| v.as_str()).unwrap_or_default();
                let peers = settings.and_then(|s| s.get("peers")).and_then(|v| v.as_array());
                if let Some(peers) = peers.filter(|_| !secret_key.is_empty()) {
                    for peer in peers {
                        let endpoint = peer.get("endpoint").and_then(|v| v.as_str()).unwrap_or_default();
                        let pub_key = peer.get("publicKey").and_then(|v| v.as_str()).unwrap_or_default();
                        if endpoint.is_empty() || pub_key.is_empty() {
                            continue;
                        }
                        let mut params = Vec::new();
                        params.push(format!("publickey={}", url_encode(pub_key)));
                        if let Some(psk) = peer.get("preSharedKey").and_then(|v| v.as_str()) {
                            if !psk.is_empty() {
                                params.push(format!("presharedkey={}", url_encode(psk)));
                            }
                        }
                        encode_wg_list_param(settings.and_then(|s| s.get("address")), "address", &mut params);
                        encode_wg_list_param(peer.get("allowedIPs"), "allowedips", &mut params);
                        encode_wg_list_param(settings.and_then(|s| s.get("dns")), "dns", &mut params);
                        if let Some(mtu) = settings.and_then(|s| s.get("mtu")).and_then(|v| v.as_u64()) {
                            if mtu > 0 {
                                params.push(format!("mtu={mtu}"));
                            }
                        }
                        if let Some(ka) = peer.get("keepAlive").and_then(|v| v.as_u64()) {
                            if ka > 0 {
                                params.push(format!("keepalive={ka}"));
                            }
                        }
                        if let Some(s_obj) = settings {
                            append_wireguard_amnezia_params(s_obj, &mut params);
                        }
                        let final_tag = if tag.is_empty() { endpoint } else { tag };
                        let link = format_wireguard_link(secret_key, endpoint, &params, final_tag);
                        if !seen.contains(&link) {
                            seen.insert(link.clone());
                            out.push(link);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn try_decode_base64_string(input: &str) -> Option<String> {
    let compact: String = input.chars().filter(|ch| !ch.is_whitespace()).collect();
    if compact.len() < 4 {
        return None;
    }
    let mut padded = compact.clone();
    while !padded.len().is_multiple_of(4) {
        padded.push('=');
    }
    for candidate in [&compact, &padded] {
        for engine in [URL_SAFE_NO_PAD, URL_SAFE, STANDARD_NO_PAD, STANDARD] {
            if let Ok(bytes) = engine.decode(candidate.as_bytes()) {
                if let Ok(text) = String::from_utf8(bytes) {
                    if text.contains("://") || text.contains("outbounds") || text.contains("[Interface]") {
                        return Some(text);
                    }
                }
            }
        }
    }
    None
}

/// Decodes a subscription body into individual share links. Accepts a plain
/// newline-separated list, Base64 (standard or URL-safe, with or without
/// padding), Sing-Box JSON outbounds, and Xray/V2Ray JSON configs.
pub fn decode_payload(payload: &str) -> std::result::Result<Vec<String>, String> {
    let trimmed = payload.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }

    if trimmed.contains("[Interface]") && trimmed.contains("[Peer]") {
        return Ok(vec![format!(
            "wireguard://{}",
            URL_SAFE_NO_PAD.encode(trimmed.as_bytes())
        )]);
    }

    let mut out = Vec::new();
    let mut seen = HashSet::new();

    let parse_candidate = |text: &str, out: &mut Vec<String>, seen: &mut HashSet<String>| {
        let t = text.trim();
        if t.starts_with('{') || t.starts_with('[') {
            extract_from_json(t, out, seen);
            if !out.is_empty() {
                return;
            }
        }
        extract_direct_links(t, out, seen);
        if out.is_empty() {
            extract_from_json(t, out, seen);
        }
    };

    // 1. Direct text scan / JSON parse
    parse_candidate(trimmed, &mut out, &mut seen);

    // 2. Base64 decode
    if out.is_empty() {
        if let Some(decoded) = try_decode_base64_string(trimmed) {
            parse_candidate(&decoded, &mut out, &mut seen);
            // Double base64 check
            if out.is_empty() {
                if let Some(double_decoded) = try_decode_base64_string(&decoded) {
                    parse_candidate(&double_decoded, &mut out, &mut seen);
                }
            }
        }
    }

    // 4. Line-by-line fallback
    if out.is_empty() {
        for line in trimmed.lines() {
            let l = line.trim();
            if l.contains("://") && !seen.contains(l) {
                seen.insert(l.to_string());
                out.push(l.to_string());
            }
        }
    }

    if out.is_empty() {
        return Err("payload contains no valid proxy profiles (checked VLESS, Hysteria2, Trojan, Shadowsocks, WireGuard, Sing-Box & Xray formats)".to_string());
    }

    Ok(out)
}

/// CRUD and node storage on top of the `xray` database.
pub struct SubscriptionStore {
    db: Interface,
}

impl SubscriptionStore {
    /// Creates the store, registering the `xray` database if needed.
    pub fn new(databases: &Arc<Databases>) -> Result<Self> {
        if !databases.is_registered(XRAY_DB) {
            databases.register(DatabaseInfo {
                name: XRAY_DB.to_string(),
                description: "Xray subscriptions and discovered nodes".to_string(),
                storage_type: "sqlite".to_string(),
                shadow_delete: false,
            })?;
        }
        Ok(SubscriptionStore {
            db: databases.interface(Options {
                local: true,
                internal: true,
                ..Options::default()
            }),
        })
    }

    pub fn list(&self) -> Result<Vec<Subscription>> {
        let query = Query::new(&format!("{XRAY_DB}:{SUBSCRIPTION_PREFIX}"));
        let mut subscriptions: Vec<Subscription> = self
            .db
            .query(&query)?
            .into_iter()
            .filter_map(|record| match record.decode::<Subscription>() {
                Ok(sub) => Some(sub),
                Err(error) => {
                    tracing::warn!(%error, key = %record.key.key, "xray: failed to decode subscription record");
                    None
                }
            })
            .collect();
        subscriptions.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        Ok(subscriptions)
    }

    pub fn get(&self, id: &str) -> Result<Subscription> {
        let record = self.db.get(&full_key(&subscription_key(id)))?;
        Ok(record.decode::<Subscription>()?)
    }

    pub fn add(&self, request: &AddSubscriptionRequest) -> Result<Subscription> {
        let trimmed = request.url.trim();
        if trimmed.is_empty() {
            return Err(Error::InvalidRequest("url or links is required".into()));
        }
        let id = id_for(trimmed);
        let name = if !request.name.trim().is_empty() {
            request.name.trim().to_string()
        } else if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            format!("Subscription {id}")
        } else if let Some(pos) = trimmed.find('#') {
            let fragment = &trimmed[pos + 1..];
            let tag = fragment.split_whitespace().next().unwrap_or(fragment);
            format!("Node: {tag}")
        } else {
            "Custom Links".to_string()
        };
        let hwid = request
            .hwid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                if request.random_hwid {
                    generate_random_hwid()
                } else {
                    String::new()
                }
            });
        let subscription = Subscription {
            id: id.clone(),
            name,
            url: trimmed.to_string(),
            enabled: request.enabled,
            last_updated: 0,
            node_count: 0,
            hwid,
        };
        self.save(&subscription)?;
        Ok(subscription)
    }

    pub fn update(&self, request: &UpdateSubscriptionRequest) -> Result<Subscription> {
        if request.id.is_empty() {
            return Err(Error::InvalidRequest("id is required".into()));
        }
        let mut subscription = self.get(&request.id)?;
        if let Some(name) = &request.name {
            if name.trim().is_empty() {
                return Err(Error::InvalidRequest("name must not be empty".into()));
            }
            subscription.name = name.trim().to_string();
        }
        if let Some(url) = &request.url {
            if url.trim().is_empty() {
                return Err(Error::InvalidRequest("url must not be empty".into()));
            }
            subscription.url = url.trim().to_string();
        }
        if let Some(enabled) = request.enabled {
            subscription.enabled = enabled;
        }
        if request.random_hwid == Some(true) {
            subscription.hwid = generate_random_hwid();
        } else if let Some(hwid) = &request.hwid {
            subscription.hwid = hwid.trim().to_string();
        }
        self.save(&subscription)?;
        Ok(subscription)
    }

    pub fn remove(&self, id: &str) -> Result<()> {
        self.get(id)?;
        self.remove_nodes(id)?;
        if self
            .active_raw()
            .and_then(|value| value.split_once(':').map(|(subscription, _)| subscription.to_string()))
            .as_deref()
            == Some(id)
        {
            self.clear_active();
        }
        self.db.delete(&full_key(&subscription_key(id)))?;
        Ok(())
    }

    /// Refreshes one or all enabled subscriptions and returns the number of
    /// discovered nodes.
    pub fn refresh(
        &self,
        id: &str,
        fetcher: &dyn SubscriptionFetcher,
        geoip: Option<&GeoIp>,
    ) -> Result<usize> {
        let subscriptions = if id.is_empty() {
            self.list()?
                .into_iter()
                .filter(|subscription| subscription.enabled)
                .collect::<Vec<_>>()
        } else {
            vec![self.get(id)?]
        };
        let mut total = 0;
        for mut subscription in subscriptions {
            let body = if !subscription.url.starts_with("http://") && !subscription.url.starts_with("https://") {
                subscription.url.clone()
            } else {
                let hwid_opt = (!subscription.hwid.is_empty()).then_some(subscription.hwid.as_str());
                match fetcher.fetch_with_hwid(&subscription.url, hwid_opt) {
                    Ok(body) => body,
                    Err(error) => {
                        tracing::warn!(%error, id = %subscription.id, "xray: failed to refresh subscription");
                        continue;
                    }
                }
            };
            let links = match decode_payload(&body) {
                Ok(links) => links,
                Err(error) => {
                    tracing::warn!(%error, id = %subscription.id, "xray: failed to decode subscription payload");
                    continue;
                }
            };
            let mut nodes = Vec::new();
            for link in links {
                match parse_profile(&link, &subscription.id, geoip) {
                    Ok(node) => nodes.push(node),
                    Err(error) => tracing::debug!(%error, "xray: skipping profile"),
                }
            }
            if !nodes.is_empty() {
                self.replace_nodes(&subscription.id, &nodes)?;
                subscription.last_updated = crate::now();
                subscription.node_count = nodes.len();
                total += nodes.len();
                self.save(&subscription)?;
            } else {
                tracing::warn!(id = %subscription.id, "xray: subscription yielded 0 valid nodes");
            }
        }
        Ok(total)
    }

    /// Re-resolves country code, name, and city-level coordinates for all stored
    /// nodes using local GeoIP databases with an online city-level fallback when
    /// local data only provides country centers or is unavailable.
    pub fn refresh_all_locations(&self, geoip: &GeoIp) -> Result<usize> {
        self.refresh_all_locations_with_online(geoip, true)
    }

    pub(crate) fn refresh_all_locations_with_online(
        &self,
        geoip: &GeoIp,
        allow_online: bool,
    ) -> Result<usize> {
        let nodes = self.list_nodes()?;
        if nodes.is_empty() {
            return Ok(0);
        }

        // First pass: resolve IPs and query local MMDB databases.
        struct LocalGeo {
            cc: String,
            cname: String,
            lat: Option<f64>,
            lon: Option<f64>,
            city_level: bool,
            public_ip: Option<std::net::IpAddr>,
        }

        let mut locals = Vec::with_capacity(nodes.len());
        let mut need_online = Vec::new();
        let mut seen_ips = HashSet::new();

        for node in &nodes {
            let ips = crate::parser::resolve_ips(&node.address);
            let public_ip = ips.iter().copied().find(|ip| is_public_ip(*ip));
            let mut cc = String::new();
            let mut cname = String::new();
            let mut lat = None;
            let mut lon = None;
            let mut city_level = false;

            for ip in &ips {
                let Ok(loc) = geoip.get_location(*ip) else {
                    continue;
                };
                if !loc.country.code.is_empty() && loc.country.code != "__" {
                    cc = loc.country.code.clone();
                    cname = pm_geoip::country_info(&cc)
                        .map(|info| info.name.clone())
                        .unwrap_or_else(|| loc.country.name.clone());
                }
                if loc.coordinates.latitude != 0.0 || loc.coordinates.longitude != 0.0 {
                    lat = Some(loc.coordinates.latitude);
                    lon = Some(loc.coordinates.longitude);
                    if !cc.is_empty()
                        && !crate::parser::is_country_center_coords(
                            &cc,
                            loc.coordinates.latitude,
                            loc.coordinates.longitude,
                        )
                    {
                        city_level = true;
                    }
                }
                if !cc.is_empty() {
                    break;
                }
            }

            if allow_online && !city_level {
                if let Some(ip) = public_ip {
                    if seen_ips.insert(ip) {
                        need_online.push(ip);
                    }
                }
            }

            locals.push(LocalGeo {
                cc,
                cname,
                lat,
                lon,
                city_level,
                public_ip,
            });
        }

        // Batch-fetch city-level GeoIP only for nodes that lacked local city coords.
        let online_map = if allow_online && !need_online.is_empty() {
            fetch_online_city_geoip(&need_online)
        } else {
            std::collections::HashMap::new()
        };

        let mut updated = 0usize;
        for (mut node, local) in nodes.into_iter().zip(locals.into_iter()) {
            let mut cc = local.cc;
            let mut cname = local.cname;
            let mut lat = local.lat;
            let mut lon = local.lon;

            if !local.city_level {
                if let Some(ip) = local.public_ip {
                    if let Some(hit) = online_map.get(&ip) {
                        if !hit.cc.is_empty() {
                            cc = hit.cc.clone();
                            cname = pm_geoip::country_info(&cc)
                                .map(|info| info.name.clone())
                                .unwrap_or_else(|| hit.cname.clone());
                        }
                        if hit.lat.is_some() && hit.lon.is_some() {
                            lat = hit.lat;
                            lon = hit.lon;
                        }
                    }
                }
            }

            if cc.is_empty() {
                if let Some((name_cc, name_full)) = crate::parser::country_from_name(&node.name) {
                    cc = name_cc;
                    cname = name_full;
                }
            }

            if (lat.is_none() || lon.is_none()) && !cc.is_empty() {
                if cc == "EU" {
                    lat = Some(50.85);
                    lon = Some(4.35);
                } else if let Some(info) = pm_geoip::country_info(&cc) {
                    if info.center.latitude != 0.0 || info.center.longitude != 0.0 {
                        lat = Some(info.center.latitude);
                        lon = Some(info.center.longitude);
                    }
                }
            }

            let coords_changed = |old: Option<f64>, new: Option<f64>| -> bool {
                match (old, new) {
                    (_, None) => false,
                    (None, Some(_)) => true,
                    (Some(a), Some(b)) => (a - b).abs() > 1e-4,
                }
            };
            let changed = (!cc.is_empty() && cc != node.country_code)
                || (!cname.is_empty() && cname != node.country_name)
                || coords_changed(node.latitude, lat)
                || coords_changed(node.longitude, lon);
            if changed {
                if !cc.is_empty() {
                    node.country_code = cc;
                }
                if !cname.is_empty() {
                    node.country_name = cname;
                }
                if lat.is_some() {
                    node.latitude = lat;
                }
                if lon.is_some() {
                    node.longitude = lon;
                }
                self.save_node(&node)?;
                updated += 1;
            }
        }
        Ok(updated)
    }

    pub fn list_nodes(&self) -> Result<Vec<XrayNode>> {
        let query = Query::new(&format!("{XRAY_DB}:{NODE_PREFIX}"));
        let mut nodes: Vec<XrayNode> = self
            .db
            .query(&query)?
            .into_iter()
            .filter_map(|record| record.decode::<XrayNode>().ok())
            .collect();
        nodes.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        Ok(nodes)
    }

    pub fn list_nodes_for_subscription(&self, subscription_id: &str) -> Result<Vec<XrayNode>> {
        let prefix = format!("{XRAY_DB}:{NODE_PREFIX}{subscription_id}:");
        let mut nodes: Vec<XrayNode> = self
            .db
            .query(&Query::new(&prefix))?
            .into_iter()
            .filter_map(|record| record.decode::<XrayNode>().ok())
            .collect();
        nodes.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        Ok(nodes)
    }

    /// Deletes every node belonging to a subscription.
    pub fn remove_nodes(&self, subscription_id: &str) -> Result<()> {
        let prefix = format!("{XRAY_DB}:{NODE_PREFIX}{subscription_id}:");
        for record in self.db.query(&Query::new(&prefix))? {
            self.db.delete(&full_key(&record.key.key))?;
        }
        Ok(())
    }

    pub fn get_node(&self, id: &str) -> Result<XrayNode> {
        self.list_nodes()?
            .into_iter()
            .find(|node| node.id == id)
            .ok_or_else(|| Error::NodeNotFound(id.to_string()))
    }

    /// Saves or updates a single node in persistent storage without altering siblings.
    pub fn save_node(&self, node: &XrayNode) -> Result<()> {
        if !is_safe_node_id(&node.id) {
            return Err(Error::Config(format!("invalid node id: {}", node.id)));
        }
        let key = Key::new(XRAY_DB, &node_key(&node.subscription_id, &node.id));
        let record = Record::from_typed(key, Meta::default(), node)?;
        Ok(self.db.put(record)?)
    }

    /// Removes a single node by ID and clears active/last pointers if needed.
    pub fn remove_node(&self, id: &str) -> Result<()> {
        let node = self.get_node(id)?;
        let key = full_key(&node_key(&node.subscription_id, &node.id));
        self.db.delete(&key)?;
        if self.active_node_id().as_deref() == Some(id) {
            self.clear_active();
        }
        if self.last_node_id().as_deref() == Some(id) {
            self.clear_last_node();
        }
        Ok(())
    }

    /// Replaces all nodes of a subscription, deleting nodes that disappeared.
    pub fn replace_nodes(&self, subscription_id: &str, nodes: &[XrayNode]) -> Result<()> {
        let existing_rules: std::collections::HashMap<String, (Vec<String>, String, bool)> = self
            .list_nodes_for_subscription(subscription_id)
            .unwrap_or_default()
            .into_iter()
            .filter(|n| !n.routing_rules.is_empty() || !n.rule_preset.is_empty() || n.ignore_lan)
            .map(|n| (n.id, (n.routing_rules, n.rule_preset, n.ignore_lan)))
            .collect();

        let prefix = format!("{XRAY_DB}:{NODE_PREFIX}{subscription_id}:");
        let old: Vec<String> = self
            .db
            .query(&Query::new(&prefix))?
            .into_iter()
            .map(|record| record.key.key)
            .collect();
        for node in nodes {
            if !is_safe_node_id(&node.id) {
                return Err(Error::Config(format!("invalid node id: {}", node.id)));
            }
            let mut node = node.clone();
            if let Some((rules, preset, ignore_lan)) = existing_rules.get(&node.id) {
                if node.routing_rules.is_empty() && node.rule_preset.is_empty() {
                    node.routing_rules = rules.clone();
                    node.rule_preset = preset.clone();
                }
                node.ignore_lan |= *ignore_lan;
            }
            let key = Key::new(XRAY_DB, &node_key(&node.subscription_id, &node.id));
            let record = Record::from_typed(key, Meta::default(), &node)?;
            self.db.put_new(record)?;
        }
        let wanted: Vec<String> = nodes
            .iter()
            .map(|node| node_key(subscription_id, &node.id))
            .collect();
        for key in old {
            if !wanted.contains(&key) {
                self.db.delete(&format!("{XRAY_DB}:{key}"))?;
            }
        }

        // If the refresh removed the active node, clear both pointers so the
        // next connect_last() does not keep falling back to a stale record.
        if let Some(active) = self.active_raw() {
            if let Some((active_sub, active_node)) = active.split_once(':') {
                if active_sub == subscription_id
                    && !nodes.iter().any(|node| node.id == active_node)
                {
                    self.clear_active();
                    self.clear_last_node();
                }
            }
        }
        Ok(())
    }

    pub fn set_active(&self, subscription_id: &str, node_id: &str) -> Result<()> {
        let val = format!("{subscription_id}:{node_id}");
        let record = Record::from_typed(
            Key::new(XRAY_DB, ACTIVE_KEY),
            Meta::default(),
            &val,
        )?;
        let _ = self.db.put(record);
        let last_rec = Record::from_typed(
            Key::new(XRAY_DB, LAST_NODE_KEY),
            Meta::default(),
            &val,
        )?;
        Ok(self.db.put(last_rec)?)
    }

    fn active_raw(&self) -> Option<String> {
        self.db
            .get(&full_key(ACTIVE_KEY))
            .ok()
            .and_then(|record| record.decode::<String>().ok())
    }

    pub fn active_node_id(&self) -> Option<String> {
        self.active_raw()
            .and_then(|value| value.split_once(':').map(|(_, node)| node.to_string()))
    }

    pub fn active_subscription_id(&self) -> Option<String> {
        self.active_raw()
            .and_then(|value| value.split_once(':').map(|(sub, _)| sub.to_string()))
    }

    pub fn last_node_id(&self) -> Option<String> {
        self.db
            .get(&full_key(LAST_NODE_KEY))
            .ok()
            .and_then(|record| record.decode::<String>().ok())
            .and_then(|value| value.split_once(':').map(|(_, node)| node.to_string()))
            .or_else(|| self.active_node_id())
    }

    pub fn clear_active(&self) {
        let _ = self.db.delete(&full_key(ACTIVE_KEY));
    }

    /// Removes the remembered last node. Used when the stored node no longer
    /// exists, so the next connect attempt does not repeat the same failure.
    pub fn clear_last_node(&self) {
        let _ = self.db.delete(&full_key(LAST_NODE_KEY));
    }

    fn save(&self, subscription: &Subscription) -> Result<()> {
        let key = Key::new(XRAY_DB, &subscription_key(&subscription.id));
        let record = Record::from_typed(key, Meta::default(), subscription)?;
        Ok(self.db.put(record)?)
    }
}

/// Placeholder node ID helper re-exported for callers that need to correlate a
/// raw link with a stored node.
pub fn id_for_raw(subscription_id: &str, raw: &str) -> String {
    node_id(subscription_id, raw)
}

#[derive(Clone)]
struct OnlineGeoHit {
    cc: String,
    cname: String,
    lat: Option<f64>,
    lon: Option<f64>,
}

fn is_public_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let oct = v4.octets();
            !v4.is_private()
                && !v4.is_loopback()
                && !v4.is_link_local()
                && !v4.is_broadcast()
                && !v4.is_multicast()
                && !v4.is_unspecified()
                // TEST-NET-1 (192.0.2.0/24), TEST-NET-2 (198.51.100.0/24), TEST-NET-3 (203.0.113.0/24), CGNAT (100.64.0.0/10)
                && !(oct[0] == 192 && oct[1] == 0 && oct[2] == 2)
                && !(oct[0] == 198 && oct[1] == 51 && oct[2] == 100)
                && !(oct[0] == 203 && oct[1] == 0 && oct[2] == 113)
                && !(oct[0] == 100 && (oct[1] & 0xc0) == 64)
        }
        std::net::IpAddr::V6(v6) => {
            !v6.is_loopback()
                && !v6.is_unspecified()
                && !v6.is_multicast()
                && (v6.segments()[0] & 0xfe00) != 0xfc00
                && (v6.segments()[0] & 0xffc0) != 0xfe80
        }
    }
}

fn fetch_online_city_geoip(
    ips: &[std::net::IpAddr],
) -> std::collections::HashMap<std::net::IpAddr, OnlineGeoHit> {
    let mut out = std::collections::HashMap::new();
    let cfg = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(5)))
        .build();
    let agent: ureq::Agent = cfg.into();

    for chunk in ips.chunks(100) {
        let body: Vec<String> = chunk.iter().map(ToString::to_string).collect();
        let Ok(payload) = serde_json::to_string(&body) else {
            continue;
        };
        let Ok(mut resp) = agent
            .post("http://ip-api.com/batch?fields=status,query,countryCode,country,lat,lon")
            .header("Content-Type", "application/json")
            .send(payload.as_str())
        else {
            continue;
        };
        let Ok(text) = resp.body_mut().read_to_string() else {
            continue;
        };
        let Ok(items) = serde_json::from_str::<Vec<serde_json::Value>>(&text) else {
            continue;
        };
        for item in items {
            if item.get("status").and_then(|v| v.as_str()) != Some("success") {
                continue;
            }
            let Some(ip) = item
                .get("query")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<std::net::IpAddr>().ok())
            else {
                continue;
            };
            let cc = item
                .get("countryCode")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .trim()
                .to_ascii_uppercase();
            let cname = item
                .get("country")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .trim()
                .to_string();
            let lat = item.get("lat").and_then(|v| v.as_f64());
            let lon = item.get("lon").and_then(|v| v.as_f64());
            if !cc.is_empty() {
                out.insert(ip, OnlineGeoHit { cc, cname, lat, lon });
            }
        }
    }

    // Fallback for any remaining IPs if batch lookup missed them.
    let mut fallback_count = 0usize;
    for &ip in ips {
        if out.contains_key(&ip) {
            continue;
        }
        if fallback_count >= 16 {
            break;
        }
        fallback_count += 1;
        let url = format!("https://ipwho.is/{ip}");
        let Ok(mut resp) = agent.get(&url).call() else {
            continue;
        };
        let Ok(text) = resp.body_mut().read_to_string() else {
            continue;
        };
        let Ok(item) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        if item.get("success").and_then(|v| v.as_bool()) != Some(true) {
            continue;
        }
        let cc = item
            .get("country_code")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .trim()
            .to_ascii_uppercase();
        let cname = item
            .get("country")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .trim()
            .to_string();
        let lat = item.get("latitude").and_then(|v| v.as_f64());
        let lon = item.get("longitude").and_then(|v| v.as_f64());
        if !cc.is_empty() {
            out.insert(ip, OnlineGeoHit { cc, cname, lat, lon });
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct StaticFetcher(String);
    impl SubscriptionFetcher for StaticFetcher {
        fn fetch(&self, _url: &str) -> std::result::Result<String, String> {
            Ok(self.0.clone())
        }
    }

    fn store() -> (Arc<Databases>, SubscriptionStore) {
        let databases = Arc::new(Databases::without_disk());
        databases.register_injected(XRAY_DB, "test").unwrap();
        databases
            .inject(
                XRAY_DB,
                Box::new(pm_database::MemoryStorage::new()),
            )
            .unwrap();
        let store = SubscriptionStore::new(&databases).unwrap();
        (databases, store)
    }

    #[test]
    fn decodes_raw_wireguard_config_from_a_subscription() {
        let raw = "[Interface]\nPrivateKey = AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyA=\nAddress = 10.0.0.2/32\n[Peer]\nPublicKey = ISIjJCUmJygpKissLS4vMDEyMzQ1Njc4OTo7PD0+P0A=\nEndpoint = wg.example.com:51820\nAllowedIPs = 0.0.0.0/0\n";
        let links = decode_payload(raw).unwrap();
        assert_eq!(links.len(), 1);
        let node = crate::parser::parse_profile(&links[0], "sub", None).unwrap();
        assert_eq!(node.protocol, crate::Protocol::Wireguard);
        assert_eq!(node.address, "wg.example.com");
        assert_eq!(node.port, 51820);
    }

    #[test]
    fn extracts_basic_auth_and_custom_headers_from_subscription_url() {
        let (url, headers) = subscription_request(
            "https://user:pass%40example@sub.example.com/sub?header-X-Token=abc%20123&type=base64",
        );
        assert_eq!(url, "https://sub.example.com/sub?type=base64");
        assert_eq!(
            headers,
            vec![
                (
                    "Authorization".to_string(),
                    format!("Basic {}", STANDARD.encode("user:pass@example")),
                ),
                ("X-Token".to_string(), "abc 123".to_string()),
            ]
        );
        let (plain, headers) = subscription_request("https://sub.example.com/sub");
        assert_eq!(plain, "https://sub.example.com/sub");
        assert!(headers.is_empty());
    }

    #[test]
    fn decodes_plain_and_base64() {
        let plain = "vless://id@example.com:443#One\nvmess://abc#Two";
        assert_eq!(decode_payload(plain).unwrap(), vec!["vless://id@example.com:443#One", "vmess://abc#Two"]);
        let encoded = STANDARD.encode(plain.as_bytes());
        assert_eq!(decode_payload(&encoded).unwrap(), decode_payload(plain).unwrap());
    }

    #[test]
    fn refreshes_and_lists_nodes() {
        let (_databases, store) = store();
        let subscription = store
            .add(&AddSubscriptionRequest {
                name: "Test".into(),
                url: "https://example.com/sub".into(),
                enabled: true,
                ..AddSubscriptionRequest::default()
            })
            .unwrap();
        let link = "vless://00010203-0405-0607-0809-0a0b0c0d0e0f@example.com:443#DE-Node";
        let encoded = STANDARD.encode(link.as_bytes());
        let fetcher = StaticFetcher(encoded);
        assert_eq!(store.refresh(&subscription.id, &fetcher, None).unwrap(), 1);
        let nodes = store.list_nodes().unwrap();
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].country_code, "DE");
        assert_eq!(store.get(&subscription.id).unwrap().node_count, 1);
        store.remove(&subscription.id).unwrap();
        assert!(store.list_nodes().unwrap().is_empty());
    }

    #[test]
    fn refresh_all_locations_populates_coordinates() {
        let (_databases, store) = store();
        let mut node = crate::parser::parse_profile(
            "vless://00010203-0405-0607-0809-0a0b0c0d0e0f@nl1.example.com:443#NL-Amsterdam",
            "manual",
            None,
        )
        .unwrap();
        // Clear coordinates to verify refresh_all_locations repopulates them.
        node.latitude = None;
        node.longitude = None;
        store.save_node(&node).unwrap();

        let geoip = GeoIp::default();
        let updated = store.refresh_all_locations_with_online(&geoip, false).unwrap();
        assert_eq!(updated, 1);
        let reloaded = store.get_node(&node.id).unwrap();
        assert_eq!(reloaded.country_code, "NL");
        assert!(reloaded.latitude.is_some() && reloaded.longitude.is_some());
    }

    #[test]
    fn wireguard_json_round_trip_preserves_base64_keys_and_params() {
        let priv_key = "a+b/c+d/e+f/g+h/i+j/k+l/m+n/o+p/q+r/s+t/u+w=";
        let pub_key = "1+2/3+4/5+6/7+8/9+0/a+b/c+d/e+f/g+h/i+j/k+l=";
        let payload = serde_json::json!({
            "outbounds": [{
                "type": "wireguard",
                "tag": "WG-Test",
                "server": "1.2.3.4",
                "server_port": 51820,
                "private_key": priv_key,
                "peer_public_key": pub_key,
                "local_address": ["10.64.0.2/32"],
                "allowed_ips": ["10.99.0.0/16"],
                "dns": ["10.64.0.1"],
                "mtu": 1380,
                "persistent_keepalive_interval": 15
            }]
        })
        .to_string();
        let links = decode_payload(&payload).unwrap();
        assert_eq!(links.len(), 1);
        let parsed = crate::parser::parse_link(&links[0]).unwrap();
        let wg = parsed.wireguard.expect("wireguard profile");
        assert_eq!(wg.secret_key, priv_key);
        assert_eq!(wg.public_key, pub_key);
        assert_eq!(wg.addresses, vec!["10.64.0.2/32"]);
        assert_eq!(wg.allowed_ips, vec!["10.99.0.0/16"]);
        assert_eq!(wg.dns, vec!["10.64.0.1"]);
        assert_eq!(wg.mtu, 1380);
        assert_eq!(wg.keep_alive, 15);
    }

    #[test]
    fn subscription_request_strips_fragment_and_blocks_crlf_headers() {
        let (clean_url, headers) = subscription_request(
            "https://example.com/sub?token=abc&header-X-Ok=val&header-X-Bad=a%0d%0aEvil%3a1&header-Bad%3AName=v#MyLabel",
        );
        assert_eq!(clean_url, "https://example.com/sub?token=abc");
        assert_eq!(headers, vec![("X-Ok".to_string(), "val".to_string())]);
    }
}
