//! Data model of the Xray integration.
//!
//! A *subscription* is a URL that returns a list of proxy profiles (usually a
//! Base64-encoded list of `vless://`, `vmess://`, `trojan://`, `ss://`,
//! `socks://` or `https://` links, plus `hysteria2://`/`hy2://` and
//! `wireguard://`). Every profile becomes an [`XrayNode`] that the UI can
//! place on the existing SPN map.

use serde::{Deserialize, Serialize};

/// Proxy protocol of a parsed profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Vless,
    Vmess,
    Trojan,
    #[serde(rename = "shadowsocks", alias = "ss")]
    Shadowsocks,
    #[serde(rename = "socks", alias = "socks5")]
    Socks,
    #[serde(rename = "http", alias = "https")]
    Http,
    /// Hysteria 2 (`hysteria://`, `hysteria2://`, `hy2://`). Xray's outbound
    /// protocol name is `hysteria`, version 2.
    #[serde(rename = "hysteria", alias = "hysteria2", alias = "hy2")]
    Hysteria2,
    #[serde(rename = "tuic", alias = "tuic5")]
    Tuic,
    #[serde(rename = "anytls")]
    AnyTls,
    Wireguard,
    #[default]
    Unknown,
}

impl Protocol {
    /// Stable lowercase name, also used as the Xray outbound protocol.
    pub fn as_str(&self) -> &'static str {
        match self {
            Protocol::Vless => "vless",
            Protocol::Vmess => "vmess",
            Protocol::Trojan => "trojan",
            Protocol::Shadowsocks => "shadowsocks",
            Protocol::Socks => "socks",
            Protocol::Http => "http",
            Protocol::Hysteria2 => "hysteria",
            Protocol::Tuic => "tuic",
            Protocol::AnyTls => "anytls",
            Protocol::Wireguard => "wireguard",
            Protocol::Unknown => "unknown",
        }
    }

    /// Parses a protocol name, accepting the common URI spellings.
    pub fn parse(text: &str) -> Protocol {
        match text.trim().to_ascii_lowercase().as_str() {
            "vless" => Protocol::Vless,
            "vmess" => Protocol::Vmess,
            "trojan" => Protocol::Trojan,
            "ss" | "ssr" | "shadowsocks" => Protocol::Shadowsocks,
            "socks" | "socks5" | "socks5h" => Protocol::Socks,
            "http" | "https" => Protocol::Http,
            "hysteria" | "hysteria2" | "hy2" => Protocol::Hysteria2,
            "tuic" | "tuic5" => Protocol::Tuic,
            "anytls" => Protocol::AnyTls,
            "wireguard" | "wg" => Protocol::Wireguard,
            _ => Protocol::Unknown,
        }
    }
}

impl std::fmt::Display for Protocol {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One VPN endpoint extracted from a subscription.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct XrayNode {
    /// Stable identifier: a short hash of the subscription and share link.
    pub id: String,
    /// ID of the subscription this node came from.
    #[serde(rename = "subscriptionId", alias = "subscription_id")]
    pub subscription_id: String,
    /// Human-readable name from the profile fragment/link.
    pub name: String,
    /// ISO 3166-1 alpha-2 country code, when known. The UI calls this
    /// simply `country`.
    #[serde(rename = "country", alias = "country_code", default)]
    pub country_code: String,
    /// Human-readable country name, when known.
    #[serde(default)]
    pub country_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latitude: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub longitude: Option<f64>,
    pub protocol: Protocol,
    pub address: String,
    pub port: u16,
    /// Original share link. May contain credentials; never log it verbatim.
    pub raw_config: String,
    /// Optional per-node routing rules (prepended before global `xray/rules`).
    #[serde(rename = "routingRules", alias = "routing_rules", default, skip_serializing_if = "Vec::is_empty")]
    pub routing_rules: Vec<String>,
    /// Optional preset applied when switching to this node (`""`, `"ru-direct"`, `"global-vpn"`, `"custom"`).
    #[serde(rename = "rulePreset", alias = "rule_preset", default, skip_serializing_if = "String::is_empty")]
    pub rule_preset: String,
    /// Route private (LAN) addresses through this node instead of the default `- LAN` bypass.
    #[serde(rename = "ignoreLan", alias = "ignore_lan", default, skip_serializing_if = "std::ops::Not::not")]
    pub ignore_lan: bool,
}

/// Safe metadata exposed by `GET xray/nodes/{id}` for the node editor.
/// Stored UUIDs/passwords are omitted; only `hasCredential` is reported.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeEditInfo {
    pub id: String,
    pub subscription_id: String,
    pub name: String,
    pub country: String,
    pub country_name: String,
    pub protocol: String,
    pub address: String,
    pub port: u16,
    pub method: String,
    pub network: String,
    pub security: String,
    pub path: String,
    pub host: String,
    pub sni: String,
    pub fingerprint: String,
    pub alpn: Vec<String>,
    pub encryption: String,
    pub flow: String,
    pub service_name: String,
    pub header_type: String,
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
    pub headers: std::collections::BTreeMap<String, String>,
    pub plugin: String,
    pub plugin_opts: String,
    pub hy_obfs: String,
    pub hy_obfs_password: String,
    pub hy_pin: String,
    pub hy_mport: String,
    pub wg_public_key: String,
    pub wg_pre_shared_key: String,
    pub wg_addresses: Vec<String>,
    pub wg_dns: Vec<String>,
    pub wg_mtu: u16,
    pub wg_keep_alive: u16,
    pub wg_jc: u16,
    pub wg_jmin: u16,
    pub wg_jmax: u16,
    pub wg_s1: u16,
    pub wg_s2: u16,
    pub wg_s3: u16,
    pub wg_s4: u16,
    pub wg_h1: String,
    pub wg_h2: String,
    pub wg_h3: String,
    pub wg_h4: String,
    pub wg_i1: String,
    pub wg_i2: String,
    pub wg_i3: String,
    pub wg_i4: String,
    pub wg_i5: String,
    pub reality_public_key: String,
    pub reality_short_id: String,
    pub reality_spider_x: String,
    pub routing_rules: Vec<String>,
    pub rule_preset: String,
    pub ignore_lan: bool,
    pub has_credential: bool,
}

/// Request body for `PUT xray/nodes/{id}`. Empty `credential`/`password` preserves
/// existing secrets while updating editable profile/routing attributes.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UpdateNodeRequest {
    pub share_link: Option<String>,
    pub name: Option<String>,
    pub protocol: Option<String>,
    pub address: Option<String>,
    pub port: Option<u16>,
    pub credential: Option<String>,
    pub password: Option<String>,
    pub method: Option<String>,
    pub network: Option<String>,
    pub security: Option<String>,
    pub path: Option<String>,
    pub host: Option<String>,
    pub sni: Option<String>,
    pub fingerprint: Option<String>,
    pub alpn: Option<Vec<String>>,
    pub encryption: Option<String>,
    pub flow: Option<String>,
    pub service_name: Option<String>,
    pub header_type: Option<String>,
    pub xhttp_mode: Option<String>,
    pub xhttp_extra: Option<String>,
    pub grpc_multi_mode: Option<bool>,
    pub grpc_authority: Option<String>,
    pub kcp_seed: Option<String>,
    pub ws_heartbeat_period: Option<u16>,
    pub pinned_peer_cert: Option<String>,
    pub verify_peer_cert_by_name: Option<String>,
    pub ech_config_list: Option<String>,
    pub mux_enabled: Option<bool>,
    pub mux_concurrency: Option<i32>,
    pub fragment_enabled: Option<bool>,
    pub tcp_fast_open: Option<bool>,
    pub tcp_keep_alive_interval: Option<u16>,
    pub headers: Option<std::collections::BTreeMap<String, String>>,
    pub plugin: Option<String>,
    pub plugin_opts: Option<String>,
    pub hy_obfs: Option<String>,
    pub hy_obfs_password: Option<String>,
    pub hy_pin: Option<String>,
    pub hy_mport: Option<String>,
    pub wg_public_key: Option<String>,
    pub wg_pre_shared_key: Option<String>,
    pub wg_addresses: Option<Vec<String>>,
    pub wg_dns: Option<Vec<String>>,
    pub wg_mtu: Option<u16>,
    pub wg_keep_alive: Option<u16>,
    pub wg_jc: Option<u16>,
    pub wg_jmin: Option<u16>,
    pub wg_jmax: Option<u16>,
    pub wg_s1: Option<u16>,
    pub wg_s2: Option<u16>,
    pub wg_s3: Option<u16>,
    pub wg_s4: Option<u16>,
    pub wg_h1: Option<String>,
    pub wg_h2: Option<String>,
    pub wg_h3: Option<String>,
    pub wg_h4: Option<String>,
    pub wg_i1: Option<String>,
    pub wg_i2: Option<String>,
    pub wg_i3: Option<String>,
    pub wg_i4: Option<String>,
    pub wg_i5: Option<String>,
    pub reality_public_key: Option<String>,
    pub reality_short_id: Option<String>,
    pub reality_spider_x: Option<String>,
    pub routing_rules: Option<Vec<String>>,
    pub rule_preset: Option<String>,
    pub ignore_lan: Option<bool>,
}

/// A subscription, as stored in the `xray` database.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subscription {
    pub id: String,
    pub name: String,
    pub url: String,
    pub enabled: bool,
    /// Unix timestamp of the last successful refresh. The UI expects this
    /// under `added_at`.
    #[serde(rename = "added_at", alias = "last_updated", default)]
    pub last_updated: i64,
    /// Number of nodes from the last refresh.
    #[serde(default)]
    pub node_count: usize,
    /// Optional custom or generated HWID sent in the `x-hwid` header.
    /// When empty, a deterministic per-URL HWID is used.
    #[serde(default)]
    pub hwid: String,
}

/// Payload of `POST xray/subscriptions`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AddSubscriptionRequest {
    /// Optional: the UI only sends the URL.
    #[serde(default)]
    pub name: String,
    pub url: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// Explicit HWID to send in `x-hwid`.
    #[serde(default)]
    pub hwid: Option<String>,
    /// Generate and persist a fresh random HWID when `hwid` is empty.
    #[serde(rename = "randomHwid", alias = "random_hwid", default)]
    pub random_hwid: bool,
}

fn default_enabled() -> bool {
    true
}

/// Payload of `POST xray/subscriptions/update`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct UpdateSubscriptionRequest {
    /// When empty, every enabled subscription is refreshed.
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub hwid: Option<String>,
    #[serde(rename = "randomHwid", alias = "random_hwid", default)]
    pub random_hwid: Option<bool>,
}

/// Payload of `POST xray/connect`.
#[derive(Debug, Clone, Deserialize)]
pub struct ConnectRequest {
    /// The UI sends `nodeId`; an absent value means "connect last".
    #[serde(alias = "nodeId", default)]
    pub node_id: String,
    /// Local SOCKS/HTTP port; falls back to the configured port when absent.
    #[serde(default)]
    pub inbound_port: Option<u16>,
}

/// Lifecycle state of the Xray child process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ProcessState {
    #[default]
    Stopped,
    Starting,
    Running,
    Failed,
}

impl ProcessState {
    pub fn as_str(&self) -> &'static str {
        match self {
            ProcessState::Stopped => "stopped",
            ProcessState::Starting => "starting",
            ProcessState::Running => "running",
            ProcessState::Failed => "failed",
        }
    }
}

/// Traffic counters of the selected node, read from Xray's StatsService.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct TrafficStatus {
    /// Bytes sent through the proxy outbound.
    pub uplink: u64,
    /// Bytes received through the proxy outbound.
    pub downlink: u64,
}

/// Response of `GET xray/status`.
#[derive(Debug, Clone, Serialize)]
pub struct XrayStatus {
    pub enabled: bool,
    /// Configured or resolved binary path.
    pub binary: String,
    pub binary_available: bool,
    #[serde(rename = "geoipAvailable", alias = "geoip_available")]
    pub geoip_available: bool,
    #[serde(rename = "geositeAvailable", alias = "geosite_available")]
    pub geosite_available: bool,
    pub state: ProcessState,
    /// UI-facing alias of `node_id`.
    #[serde(rename = "nodeId", alias = "node_id", skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inbound_address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Convenience fields consumed by the Angular UI.
    pub connected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    /// Live traffic counters, when a StatsService API is configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub traffic: Option<TrafficStatus>,
    /// Real detected exit node IP (for cascading proxies or CDN frontends).
    #[serde(rename = "exitIp", alias = "exit_ip", skip_serializing_if = "Option::is_none")]
    pub exit_ip: Option<String>,
    #[serde(rename = "exitCountry", alias = "exit_country", skip_serializing_if = "Option::is_none")]
    pub exit_country: Option<String>,
    #[serde(rename = "exitLatitude", alias = "exit_latitude", skip_serializing_if = "Option::is_none")]
    pub exit_latitude: Option<f64>,
    #[serde(rename = "exitLongitude", alias = "exit_longitude", skip_serializing_if = "Option::is_none")]
    pub exit_longitude: Option<f64>,
    /// Local inbound ports allocated for extra per-app VPN nodes (`node_id -> port`).
    #[serde(rename = "appNodePorts", alias = "app_node_ports", default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub app_node_ports: std::collections::HashMap<String, u16>,
}

/// Response of `GET xray/nodes`.
#[derive(Debug, Serialize)]
pub struct NodesResponse {
    pub nodes: Vec<XrayNode>,
}
