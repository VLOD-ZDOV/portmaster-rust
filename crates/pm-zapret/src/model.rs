//! Data models for Zapret v2 and Flowseal integration.

use serde::{Deserialize, Serialize};

/// Supported Zapret distribution flavors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ZapretFlavor {
    Zapret2,
    Flowseal,
}

impl ZapretFlavor {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "flowseal" => Self::Flowseal,
            _ => Self::Zapret2,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Zapret2 => "zapret2",
            Self::Flowseal => "flowseal",
        }
    }
}

/// A Zapret DPI-bypass strategy profile (built-in, Flowseal-imported, or user-created).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZapretProfile {
    pub id: String,
    pub name: String,
    pub flavor: ZapretFlavor,
    #[serde(default)]
    pub description: String,
    /// Arguments passed to `nfqws2` / `winws2.exe`.
    #[serde(default)]
    pub args: Vec<String>,
    /// TCP ports intercepted for this profile (e.g. "80,443").
    #[serde(default = "default_tcp_ports")]
    pub tcp_ports: String,
    /// UDP ports intercepted for this profile (e.g. "443,19294-19344,50000-50100").
    #[serde(default = "default_udp_ports")]
    pub udp_ports: String,
    /// Optional domain list applied to this profile.
    #[serde(default)]
    pub hostlist: Vec<String>,
    #[serde(default)]
    pub game_filter: bool,
    #[serde(default)]
    pub builtin: bool,
    #[serde(default)]
    pub source_file: Option<String>,
}

fn default_tcp_ports() -> String {
    "80,443".to_string()
}

fn default_udp_ports() -> String {
    "443".to_string()
}

/// Active Linux NFQUEUE / process slot summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveSlotInfo {
    pub slot: u8,
    pub qnum: u16,
    pub mark: u32,
    pub profile_id: String,
    pub profile_name: String,
    pub pid: Option<u32>,
    pub apps_count: usize,
}

/// Live status returned by `/api/v1/zapret/status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZapretStatus {
    pub enabled: bool,
    pub running: bool,
    pub flavor: String,
    pub active_profile_id: String,
    pub active_profile_name: String,
    pub zapret2_installed: bool,
    pub zapret2_version: String,
    pub flowseal_installed: bool,
    pub flowseal_version: String,
    pub supports_flowseal: bool,
    pub per_app_isolation: String,
    pub pids: Vec<u32>,
    #[serde(default)]
    pub active_slots: Vec<ActiveSlotInfo>,
    /// True when the Windows Portmaster firewall/kext is currently running and
    /// will be stopped by `/zapret/start`. Always false on other platforms.
    #[serde(default)]
    pub windows_firewall_active: bool,
    #[serde(default)]
    pub error: Option<String>,
}

/// Result of probing a single strategy during auto-tuning.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoTuneCandidateResult {
    pub profile_id: String,
    pub name: String,
    pub flavor: String,
    pub youtube_ok: bool,
    pub youtube_ms: Option<u64>,
    #[serde(default)]
    pub youtube_error: Option<String>,
    pub discord_ok: bool,
    pub discord_ms: Option<u64>,
    #[serde(default)]
    pub discord_error: Option<String>,
    pub score: i64,
}

/// Live progress and ranked results of strategy auto-tuning.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoTuneStatus {
    pub running: bool,
    pub flavor: String,
    pub targets: Vec<String>,
    pub current_index: usize,
    pub total: usize,
    pub current_profile: String,
    #[serde(default)]
    pub best_profile_id: Option<String>,
    #[serde(default)]
    pub results: Vec<AutoTuneCandidateResult>,
    #[serde(default)]
    pub error: Option<String>,
}

impl Default for AutoTuneStatus {
    fn default() -> Self {
        Self {
            running: false,
            flavor: "zapret2".to_string(),
            targets: vec!["youtube".to_string(), "discord".to_string()],
            current_index: 0,
            total: 0,
            current_profile: String::new(),
            best_profile_id: None,
            results: Vec::new(),
            error: None,
        }
    }
}

/// Per-app Zapret override collected from local profiles.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AppZapretOverride {
    pub app_id: String,
    /// `"default"` | `"enabled"` | `"disabled"`
    pub mode: String,
    pub profile_id: String,
    pub custom_args: String,
    /// Normalized lowercase executable basenames (e.g. `discord.exe`) extracted from profile paths.
    pub process_names: Vec<String>,
}
