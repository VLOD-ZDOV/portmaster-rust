//! Data models for Zapret v2 and Flowseal integration.

use serde::{Deserialize, Serialize};

/// Supported DPI bypass engine flavors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ZapretFlavor {
    Native,
    ByeDpi,
    Zapret2,
    Flowseal,
}

impl ZapretFlavor {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "native" | "rust" | "builtin" => Self::Native,
            "byedpi" | "ciadpi" => Self::ByeDpi,
            "flowseal" => Self::Flowseal,
            _ => Self::Zapret2,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::ByeDpi => "byedpi",
            Self::Zapret2 => "zapret2",
            Self::Flowseal => "flowseal",
        }
    }

    /// Returns true for userspace proxy-based engines that never require WinDivert.
    pub fn uses_local_proxy(self) -> bool {
        matches!(self, Self::Native | Self::ByeDpi)
    }

    /// Returns true when running this flavor on Windows conflicts with Portmaster's WFP driver.
    pub fn uses_windivert(self) -> bool {
        cfg!(windows) && !self.uses_local_proxy()
    }
}

/// Persisted verification summary for a single DPI bypass strategy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StrategyCheckResult {
    pub profile_id: String,
    pub flavor: String,
    pub checked_at: i64,
    pub youtube_ok: bool,
    #[serde(default)]
    pub youtube_ms: Option<u64>,
    #[serde(default)]
    pub youtube_error: Option<String>,
    #[serde(default)]
    pub video_ok: bool,
    #[serde(default)]
    pub video_ms: Option<u64>,
    #[serde(default)]
    pub video_error: Option<String>,
    #[serde(default)]
    pub cap16k_ok: bool,
    #[serde(default)]
    pub cap16k_ms: Option<u64>,
    pub discord_ok: bool,
    #[serde(default)]
    pub discord_ms: Option<u64>,
    #[serde(default)]
    pub discord_error: Option<String>,
    #[serde(default)]
    pub quic_ok: bool,
    #[serde(default)]
    pub quic_ms: Option<u64>,
    #[serde(default)]
    pub quic_error: Option<String>,
    #[serde(default)]
    pub voice_ok: bool,
    #[serde(default)]
    pub voice_ms: Option<u64>,
    #[serde(default)]
    pub voice_error: Option<String>,
    #[serde(default)]
    pub passed_checks: usize,
    #[serde(default)]
    pub total_checks: usize,
    #[serde(default)]
    pub success_percent: u8,
    #[serde(default)]
    pub median_ms: Option<u64>,
    #[serde(default)]
    pub score: i64,
}

impl StrategyCheckResult {
    pub fn from_candidate(c: &AutoTuneCandidateResult, checked_at: i64) -> Self {
        Self {
            profile_id: c.profile_id.clone(),
            flavor: c.flavor.clone(),
            checked_at,
            youtube_ok: c.youtube_ok,
            youtube_ms: c.youtube_ms,
            youtube_error: c.youtube_error.clone(),
            video_ok: c.video_ok,
            video_ms: c.video_ms,
            video_error: c.video_error.clone(),
            cap16k_ok: c.cap16k_ok,
            cap16k_ms: c.cap16k_ms,
            discord_ok: c.discord_ok,
            discord_ms: c.discord_ms,
            discord_error: c.discord_error.clone(),
            quic_ok: c.quic_ms.is_some(),
            quic_ms: c.quic_ms,
            quic_error: c.quic_error.clone(),
            voice_ok: c.voice_ms.is_some(),
            voice_ms: c.voice_ms,
            voice_error: c.voice_error.clone(),
            passed_checks: c.passed_checks,
            total_checks: c.total_checks,
            success_percent: c.success_percent,
            median_ms: c.median_ms,
            score: c.score,
        }
    }

    pub fn meets_targets(&self, youtube: bool, discord: bool) -> bool {
        self.score > 0
            && self.total_checks > 0
            && (youtube || discord)
            && (!youtube || self.youtube_ok)
            && (!discord || self.discord_ok)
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
    /// Last persisted verification result for this strategy, if any.
    #[serde(default)]
    pub last_check: Option<StrategyCheckResult>,
}

impl ZapretProfile {
    /// Compares the executable definition of two profiles, ignoring cached check results.
    pub fn same_definition(&self, other: &Self) -> bool {
        self.id == other.id
            && self.flavor == other.flavor
            && self.args == other.args
            && self.tcp_ports == other.tcp_ports
            && self.udp_ports == other.udp_ports
            && self.hostlist == other.hostlist
            && self.game_filter == other.game_filter
            && self.builtin == other.builtin
    }
}

fn default_tcp_ports() -> String {
    "80,443".to_string()
}

fn default_udp_ports() -> String {
    "443".to_string()
}

/// Active DPI-bypass slot / process summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveSlotInfo {
    pub slot: u8,
    pub qnum: u16,
    pub mark: u32,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub flavor: String,
    #[serde(default)]
    pub is_global: bool,
    pub profile_id: String,
    pub profile_name: String,
    pub pid: Option<u32>,
    pub apps_count: usize,
    #[serde(default)]
    pub app_ids: Vec<String>,
}

/// Live status returned by `/api/v1/zapret/status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZapretStatus {
    #[serde(default)]
    pub windows: bool,
    pub enabled: bool,
    pub running: bool,
    pub flavor: String,
    pub active_profile_id: String,
    pub active_profile_name: String,
    #[serde(default)]
    pub native_available: bool,
    #[serde(default)]
    pub byedpi_installed: bool,
    #[serde(default)]
    pub byedpi_version: String,
    pub zapret2_installed: bool,
    pub zapret2_version: String,
    pub flowseal_installed: bool,
    pub flowseal_version: String,
    pub supports_flowseal: bool,
    #[serde(default)]
    pub uses_windivert: bool,
    pub per_app_isolation: String,
    pub pids: Vec<u32>,
    #[serde(default)]
    pub active_slots: Vec<ActiveSlotInfo>,
    /// True when the Windows Portmaster firewall/kext is currently running and
    /// will be stopped by `/zapret/start`. Always false on other platforms or
    /// for userspace engines (ByeDPI).
    #[serde(default)]
    pub windows_firewall_active: bool,
    /// `"portmaster"` (firewall active, userspace ByeDPI allowed) or `"zapret"`
    /// (Windows firewall paused while WinDivert Zapret runs).
    #[serde(default)]
    pub windows_mode: String,
    #[serde(default)]
    pub firewall_paused_by_zapret: bool,
    #[serde(default)]
    pub watchdog_enabled: bool,
    #[serde(default)]
    pub watchdog_status: String,
    #[serde(default)]
    pub watchdog_last_check: i64,
    #[serde(default)]
    pub watchdog_last_switch: Option<String>,
    #[serde(default)]
    pub watchdog_failures: u32,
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
    #[serde(default)]
    pub video_ok: bool,
    #[serde(default)]
    pub video_ms: Option<u64>,
    #[serde(default)]
    pub video_error: Option<String>,
    #[serde(default)]
    pub cap16k_ok: bool,
    #[serde(default)]
    pub cap16k_ms: Option<u64>,
    pub discord_ok: bool,
    pub discord_ms: Option<u64>,
    #[serde(default)]
    pub discord_error: Option<String>,
    #[serde(default)]
    pub quic_ms: Option<u64>,
    #[serde(default)]
    pub quic_host: Option<String>,
    #[serde(default)]
    pub quic_error: Option<String>,
    #[serde(default)]
    pub voice_ms: Option<u64>,
    #[serde(default)]
    pub voice_live: bool,
    #[serde(default)]
    pub voice_error: Option<String>,
    #[serde(default)]
    pub passed_checks: usize,
    #[serde(default)]
    pub total_checks: usize,
    #[serde(default)]
    pub success_percent: u8,
    #[serde(default)]
    pub median_ms: Option<u64>,
    #[serde(default)]
    pub p95_ms: Option<u64>,
    #[serde(default)]
    pub generation: usize,
    /// Private immutable snapshot for selection and watchdog revalidation.
    #[serde(skip)]
    pub(crate) profile: Option<ZapretProfile>,
    #[serde(default)]
    pub args: Vec<String>,
    pub score: i64,
}

impl AutoTuneCandidateResult {
    /// True when every requested core target passed, so the strategy is safe to auto-apply.
    pub fn meets_targets(&self, youtube: bool, discord: bool) -> bool {
        self.score > 0
            && self.total_checks > 0
            && (youtube || discord)
            && (!youtube || self.youtube_ok)
            && (!discord || self.discord_ok)
    }
}

/// Live progress and ranked results of strategy auto-tuning.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoTuneStatus {
    pub running: bool,
    pub flavor: String,
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub seed: Option<u32>,
    #[serde(default)]
    pub generation: usize,
    pub targets: Vec<String>,
    pub current_index: usize,
    pub total: usize,
    pub current_profile: String,
    #[serde(default)]
    pub voice_state: String,
    #[serde(default)]
    pub best_profile_id: Option<String>,
    #[serde(default)]
    pub best_youtube_id: Option<String>,
    #[serde(default)]
    pub best_discord_id: Option<String>,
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
            mode: "presets".to_string(),
            seed: None,
            generation: 0,
            targets: vec!["youtube".to_string(), "discord".to_string()],
            current_index: 0,
            total: 0,
            current_profile: String::new(),
            voice_state: String::new(),
            best_profile_id: None,
            best_youtube_id: None,
            best_discord_id: None,
            results: Vec::new(),
            error: None,
        }
    }
}

/// Direct network DPI diagnostics report (no bypass applied).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DpiDiagnosticReport {
    pub checked_at: i64,
    pub internet_ok: bool,
    pub youtube_tls_ok: bool,
    pub youtube_error: Option<String>,
    pub cap16k_ok: bool,
    pub cap16k_error: Option<String>,
    pub discord_tls_ok: bool,
    pub discord_error: Option<String>,
    pub summary_en: String,
    pub summary_ru: String,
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
