//! Xray integration for the Portmaster core.
//!
//! The Rust Xray core lives in a separate, MPL-2.0 licensed workspace and is
//! therefore **not** linked into this GPL-3.0 crate. Instead the `xray-rust`
//! binary is launched as a child process:
//!
//! ```text
//! xray-rust run -config <config.json>
//! ```
//!
//! The crate stores subscriptions in `pm-database`, fetches and parses their
//! profiles into [`model::XrayNode`]s (including countries for the SPN map),
//! generates an Xray JSON config, manages the child process and exposes a REST
//! API through `pm-api`.

pub mod api;
pub mod config;
pub mod error;
pub mod manager;
pub mod model;
pub mod parser;
pub mod speedtest;
pub mod stats;
pub mod subscription;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

use pm_config::{Config, ConfigOption, PossibleValue};
use pm_database::Databases;
use pm_geoip::GeoIp;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub use config::{InboundProtocol, DEFAULT_INBOUND_PORT};
pub use error::{Error, Result};
pub use manager::{ChildHandle, ProcessAdapter, SystemProcessAdapter, XrayManager};
pub use model::{
    AddSubscriptionRequest, ConnectRequest, NodeEditInfo, NodesResponse, ProcessState, Protocol,
    Subscription, TrafficStatus, UpdateNodeRequest, UpdateSubscriptionRequest, XrayNode,
    XrayStatus,
};
pub use speedtest::{LatencyResult, PingMode, SpeedtestResult, DEFAULT_SPEEDTEST_URLS};
pub use stats::{
    GrpcResponse, GrpcStats, GrpcStatus, GrpcTransport, H2Transport, NoopTrafficStats, StatsError,
    StatsService, TrafficCounter, TrafficSnapshot, TrafficStats, DEFAULT_STATS_PORT, GET_STATS_PATH,
    QUERY_STATS_PATH,
};
pub use subscription::{HttpFetcher, SubscriptionFetcher, SubscriptionStore, XRAY_DB};

/// Path of the Xray binary in the configuration.
pub const CFG_XRAY_BINARY: &str = "core/xrayBinary";
/// Whether the Xray integration is enabled.
pub const CFG_XRAY_ENABLE: &str = "xray/enable";
/// Whether Xray automatically reconnects to the last server on startup.
pub const CFG_XRAY_AUTO_CONNECT: &str = "xray/autoConnect";
/// Local SOCKS/HTTP port exposed by Xray.
pub const CFG_XRAY_INBOUND_PORT: &str = "xray/inboundPort";
/// Local inbound protocol: `socks` or `http`.
pub const CFG_XRAY_INBOUND_PROTOCOL: &str = "xray/inboundProtocol";
/// Port of the local gRPC API inbound exposing Xray's StatsService. 0 disables it.
pub const CFG_XRAY_STATS_PORT: &str = "xray/statsPort";
/// Primary Xray binary setting under xray namespace.
pub const CFG_XRAY_BINARY_NAMESPACED: &str = "xray/binary";
/// Automatically update the xray-rust binary and geo databases when updates
/// are available (hash-verified against the release repositories).
pub const CFG_XRAY_AUTO_UPDATE: &str = "xray/autoUpdate";
/// GitHub repository ('owner/repo') the xray-rust binary is downloaded from.
pub const CFG_XRAY_BINARY_REPO: &str = "xray/binaryRepo";
/// Custom plain-http test payload for the VPN speed test. Empty uses defaults.
pub const CFG_XRAY_SPEEDTEST_URL: &str = "xray/speedtestUrl";
/// Allow applications blocked by the filter to reach the internet through the
/// VPN when they are explicitly set to VPN mode. Off by default: blocked apps
/// stay blocked.
pub const CFG_XRAY_BLOCKED_APPS_VPN: &str = "xray/blockedAppsViaVpn";
/// Selected GeoIP/GeoSite ruleset source preset or `custom`.
pub const CFG_XRAY_GEODATA_SOURCE: &str = "xray/geodataSource";
/// Custom HTTPS URL for `geoip.dat` when `xray/geodataSource` is `custom`.
pub const CFG_XRAY_GEOIP_URL: &str = "xray/geoipUrl";
/// Custom HTTPS URL for `geosite.dat` when `xray/geodataSource` is `custom`.
pub const CFG_XRAY_GEOSITE_URL: &str = "xray/geositeUrl";
/// Binary name looked up in the bin directory and PATH.
pub const XRAY_BINARY_NAME: &str = "xray-rust";
/// Default GitHub repository for the xray-rust binary releases.
pub const DEFAULT_XRAY_BINARY_REPO: &str = "VLOD-ZDOV/xray-rs";
/// Repository of the community geoip.dat/geosite.dat rulesets.
pub const GEODATA_REPO: &str = "Loyalsoldier/v2ray-rules-dat";
/// Default geodata source preset ID.
pub const DEFAULT_GEODATA_SOURCE: &str = "loyalsoldier";

fn xray_binary_options() -> Vec<pm_config::PossibleValue> {
    #[cfg(windows)]
    {
        vec![
            pm_config::PossibleValue {
                name: "Auto-detect (%ProgramFiles%\\Portmaster, %ProgramFiles%, PATH)".to_string(),
                description: "Автоматический поиск бинарника xray-rust.exe / xray.exe в каталоге Portmaster, Program Files и PATH".to_string(),
                value: Value::String(String::new()),
            },
            pm_config::PossibleValue {
                name: "Portmaster Xray (%ProgramFiles%\\Portmaster\\xray-rust.exe)".to_string(),
                description: "Выделенный бинарник xray-rust.exe в Portmaster".to_string(),
                value: Value::String("xray-rust.exe".to_string()),
            },
            pm_config::PossibleValue {
                name: "v2rayN Binary (%ProgramFiles%\\v2rayN\\bin\\xray\\xray.exe)".to_string(),
                description: "Встроенный бинарник Xray core из v2rayN".to_string(),
                value: Value::String(r"C:\Program Files\v2rayN\bin\xray\xray.exe".to_string()),
            },
            pm_config::PossibleValue {
                name: "System binary (%ProgramFiles%\\Xray\\xray.exe)".to_string(),
                description: "Бинарник xray.exe в Program Files".to_string(),
                value: Value::String(r"C:\Program Files\Xray\xray.exe".to_string()),
            },
            pm_config::PossibleValue {
                name: "xray.exe (PATH)".to_string(),
                description: "Стандартный бинарник xray.exe из системного PATH".to_string(),
                value: Value::String("xray.exe".to_string()),
            },
        ]
    }
    #[cfg(not(windows))]
    {
        vec![
            pm_config::PossibleValue {
                name: "Auto-detect (<Portmaster dir>/xray-rust, /usr/bin, /usr/local/bin, /opt/xray-rust, PATH)".to_string(),
                description: "Automatically locate xray-rust in the Portmaster directory, standard paths, and PATH.".to_string(),
                value: Value::String(String::new()),
            },
            pm_config::PossibleValue {
                name: "xray-rust (/usr/bin/xray-rust, /usr/local/bin/xray-rust, /opt/xray-rust/xray-rust)".to_string(),
                description: "Dedicated xray-rust binary.".to_string(),
                value: Value::String("xray-rust".to_string()),
            },
            pm_config::PossibleValue {
                name: "v2rayN Binary (/opt/v2rayn-bin/bin/xray/xray)".to_string(),
                description: "Bundled Xray core binary from v2rayN (/opt/v2rayn-bin/bin/xray/xray).".to_string(),
                value: Value::String("/opt/v2rayn-bin/bin/xray/xray".to_string()),
            },
            pm_config::PossibleValue {
                name: "System binary (/usr/bin/xray)".to_string(),
                description: "System binary at /usr/bin/xray.".to_string(),
                value: Value::String("/usr/bin/xray".to_string()),
            },
            pm_config::PossibleValue {
                name: "Local binary (/usr/local/bin/xray)".to_string(),
                description: "Local binary at /usr/local/bin/xray.".to_string(),
                value: Value::String("/usr/local/bin/xray".to_string()),
            },
            pm_config::PossibleValue {
                name: "xray (PATH)".to_string(),
                description: "Standard xray binary from system PATH.".to_string(),
                value: Value::String("xray".to_string()),
            },
        ]
    }
}

/// Registers the Xray configuration options.
pub fn register_options(config: &Config) -> pm_config::Result<()> {
    let default_binary = String::new();

    config.register(
        ConfigOption::new(
            "Модуль Xray",
            CFG_XRAY_ENABLE,
            "Включение интеграции и фонового процесса Xray для проксирования.",
            pm_config::OPT_TYPE_BOOL,
            Value::Bool(true),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_USER)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(1))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("General")),
    )?;
    config.register(
        ConfigOption::new(
            "Автоподключение Xray",
            CFG_XRAY_AUTO_CONNECT,
            "Автоматически восстанавливать подключение к последнему серверу Xray при запуске Portmaster.",
            pm_config::OPT_TYPE_BOOL,
            Value::Bool(false),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_USER)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(10))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("General")),
    )?;
    config.register(
        ConfigOption::new(
            "Xray Binary",
            CFG_XRAY_BINARY_NAMESPACED,
            "Path to the Xray binary. Select a pre-installed binary or auto-detect.",
            pm_config::OPT_TYPE_STRING,
            Value::String(default_binary),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_USER)
        .with_possible_values(xray_binary_options())
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(20))
        .with_annotation(pm_config::DISPLAY_HINT_ANNOTATION, json!(pm_config::DISPLAY_HINT_ONE_OF))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("General")),
    )?;
    config.register(
        ConfigOption::new(
            "Xray Local Port",
            CFG_XRAY_INBOUND_PORT,
            "Port of the local SOCKS/HTTP proxy exposed by Xray.",
            pm_config::OPT_TYPE_INT,
            Value::from(DEFAULT_INBOUND_PORT),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_DEVELOPER)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(30))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("Development"))
        .with_validation_func(|value| match value.as_i64() {
            Some(port) if (1..=i64::from(u16::MAX)).contains(&port) => Ok(()),
            _ => Err("Xray local port must be between 1 and 65535".to_string()),
        }),
    )?;
    config.register(
        ConfigOption::new(
            "Xray Local Protocol",
            CFG_XRAY_INBOUND_PROTOCOL,
            "Local inbound protocol used by Xray: socks or http.",
            pm_config::OPT_TYPE_STRING,
            Value::String("socks".to_string()),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_DEVELOPER)
        .with_annotation(
            pm_config::DISPLAY_HINT_ANNOTATION,
            json!(pm_config::DISPLAY_HINT_ONE_OF),
        )
        .with_possible_values(vec![
            PossibleValue {
                name: "SOCKS5".to_string(),
                description: "SOCKS5 local proxy (TCP + UDP)".to_string(),
                value: Value::String("socks".to_string()),
            },
            PossibleValue {
                name: "HTTP".to_string(),
                description: "HTTP proxy (TCP only)".to_string(),
                value: Value::String("http".to_string()),
            },
        ])
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(40))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("Development")),
    )?;
    config.register(
        ConfigOption::new(
            "Xray Stats Port",
            CFG_XRAY_STATS_PORT,
            "Port of the local gRPC API inbound exposing Xray's StatsService. Set to 0 to disable traffic statistics.",
            pm_config::OPT_TYPE_INT,
            Value::from(i64::from(DEFAULT_STATS_PORT)),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_DEVELOPER)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(50))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("Development")),
    )?;
    config.register(
        ConfigOption::new(
            "Xray Auto-Update",
            CFG_XRAY_AUTO_UPDATE,
            "Automatically check and install SHA-256 verified updates for xray-rust and geo databases (geoip.dat/geosite.dat) every 6 hours.",
            pm_config::OPT_TYPE_BOOL,
            Value::Bool(false),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_USER)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(60))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("General")),
    )?;
    config.register(
        ConfigOption::new(
            "Xray Binary Repository",
            CFG_XRAY_BINARY_REPO,
            "GitHub repository ('owner/repo') providing xray-rust binary releases. Supports raw binaries (xray-<os>-<arch>) and Xray-<os>-<arch>.zip archives.",
            pm_config::OPT_TYPE_STRING,
            Value::String(DEFAULT_XRAY_BINARY_REPO.to_string()),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_DEVELOPER)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(61))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("General")),
    )?;
    config.register(
        ConfigOption::new(
            "VPN Speed Test URL",
            CFG_XRAY_SPEEDTEST_URL,
            "Custom plain http:// URL for the VPN throughput speed test. Leave empty to use built-in mirrors.",
            pm_config::OPT_TYPE_STRING,
            Value::String(String::new()),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_DEVELOPER)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(62))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("Development")),
    )?;
    config.register(
        ConfigOption::new(
            "Allow Blocked Apps via VPN",
            CFG_XRAY_BLOCKED_APPS_VPN,
            "Unexpected behavior: allow apps blocked by filter/blockInternet or defaultAction to access the internet through Xray when explicitly set to VPN mode. Disabled by default so blocked apps stay blocked.",
            pm_config::OPT_TYPE_BOOL,
            Value::Bool(false),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_USER)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(63))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("General")),
    )?;
    config.register(
        ConfigOption::new(
            "GeoIP/GeoSite Source",
            CFG_XRAY_GEODATA_SOURCE,
            "Source preset for geoip.dat and geosite.dat rulesets (loyalsoldier, runetfreedom, v2fly, metacubex, or custom).",
            pm_config::OPT_TYPE_STRING,
            Value::String(DEFAULT_GEODATA_SOURCE.to_string()),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_USER)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(64))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("General"))
        .with_possible_values(vec![
            pm_config::PossibleValue {
                name: "Loyalsoldier (v2ray-rules-dat)".to_string(),
                description: "Community rulesets from Loyalsoldier/v2ray-rules-dat".to_string(),
                value: Value::String("loyalsoldier".to_string()),
            },
            pm_config::PossibleValue {
                name: "RunetFreedom (RU)".to_string(),
                description: "Russian-focused rulesets from runetfreedom/russia-v2ray-rules-dat".to_string(),
                value: Value::String("runetfreedom".to_string()),
            },
            pm_config::PossibleValue {
                name: "V2Fly Official".to_string(),
                description: "Official v2fly/geoip and v2fly/domain-list-community databases".to_string(),
                value: Value::String("v2fly".to_string()),
            },
            pm_config::PossibleValue {
                name: "MetaCubeX".to_string(),
                description: "Rulesets from MetaCubeX/meta-rules-dat".to_string(),
                value: Value::String("metacubex".to_string()),
            },
            pm_config::PossibleValue {
                name: "Custom URLs".to_string(),
                description: "Download geoip.dat and geosite.dat from custom HTTPS URLs".to_string(),
                value: Value::String("custom".to_string()),
            },
        ]),
    )?;
    config.register(
        ConfigOption::new(
            "Custom GeoIP URL",
            CFG_XRAY_GEOIP_URL,
            "Custom HTTPS URL for downloading geoip.dat when GeoIP/GeoSite Source is set to custom.",
            pm_config::OPT_TYPE_STRING,
            Value::String(String::new()),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_USER)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(65))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("General")),
    )?;
    config.register(
        ConfigOption::new(
            "Custom GeoSite URL",
            CFG_XRAY_GEOSITE_URL,
            "Custom HTTPS URL for downloading geosite.dat when GeoIP/GeoSite Source is set to custom.",
            pm_config::OPT_TYPE_STRING,
            Value::String(String::new()),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_USER)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(66))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("General")),
    )?;

    if config.option("spn/enable").is_err() {
        if let Err(error) = config.register(
            ConfigOption::new(
                "Состояние VPN (Xray)",
                "spn/enable",
                "Внутренний флаг активности VPN-подключения через Xray.",
                pm_config::OPT_TYPE_BOOL,
                Value::Bool(false),
            )
            .with_expertise_level(pm_config::EXPERTISE_LEVEL_DEVELOPER)
            .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("General")),
        ) {
            tracing::warn!(%error, "xray: failed to register fallback spn/enable option");
        }
    }

    if config.option("xray/rules").is_err() {
        if let Err(error) = config.register(
            ConfigOption::new(
                "Правила маршрутизации Xray",
                "xray/rules",
                "Правила для доменов, geoip/geosite категорий (например geoip:ru, geosite:category-ads-all), IP-сетей и портов: маршрутизировать через VPN (+) или пускать напрямую (-).",
                pm_config::OPT_TYPE_STRING_ARRAY,
                Value::Array(Vec::new()),
            )
            .with_expertise_level(pm_config::EXPERTISE_LEVEL_USER)
            .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(25))
            .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("General")),
        ) {
            tracing::warn!(%error, "xray: failed to register fallback xray/rules option");
        }
    }

    Ok(())
}

/// Returns true if the filename stem is `xray` or `xray-rust`.
pub fn is_allowed_xray_binary_name(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    #[cfg(windows)]
    {
        let lower = name.to_ascii_lowercase();
        let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
        matches!(stem, "xray" | "xray-rust")
    }
    #[cfg(not(windows))]
    {
        matches!(name, "xray" | "xray-rust")
    }
}

/// Resolves a bare executable name in `PATH` to an existing file path.
pub fn find_in_path(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&paths) {
        let candidate = directory.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
        #[cfg(windows)]
        {
            if !name.to_ascii_lowercase().ends_with(".exe") {
                let candidate_exe = directory.join(format!("{name}.exe"));
                if candidate_exe.is_file() {
                    return Some(candidate_exe);
                }
            }
        }
    }
    None
}

#[cfg(windows)]
fn trusted_windows_xray_roots(bin_dir: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(c) = std::fs::canonicalize(bin_dir) {
        roots.push(c);
    }
    for var in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"] {
        if let Some(val) = std::env::var_os(var) {
            if let Ok(c) = std::fs::canonicalize(PathBuf::from(val)) {
                if !roots.contains(&c) {
                    roots.push(c);
                }
            }
        }
    }
    if roots.len() <= 1 {
        if let Ok(c) = std::fs::canonicalize(Path::new(r"C:\Program Files")) {
            if !roots.contains(&c) {
                roots.push(c);
            }
        }
    }
    roots
}

#[cfg(windows)]
fn path_starts_with_root_ci(canon: &Path, root: &Path) -> bool {
    let c = canon.to_string_lossy().to_ascii_lowercase();
    let r = root
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase();
    c == r || c.starts_with(&format!("{r}\\"))
}

/// Validates that `path` points to a real `xray`/`xray-rust` binary located in a
/// trusted directory with safe filesystem permissions/ownership.
pub fn validate_xray_binary_path(path: &Path, _bin_dir: &Path) -> std::result::Result<PathBuf, String> {
    if !path.is_file() {
        return Err(format!("xray binary does not exist: {}", path.display()));
    }
    if !is_allowed_xray_binary_name(path) {
        return Err(format!("untrusted xray binary name: {}", path.display()));
    }
    let canon = std::fs::canonicalize(path)
        .map_err(|e| format!("failed to canonicalize xray binary {}: {e}", path.display()))?;
    if !is_allowed_xray_binary_name(&canon) {
        return Err(format!(
            "untrusted xray symlink target: {}",
            canon.display()
        ));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let file_meta = std::fs::metadata(&canon)
            .map_err(|e| format!("failed to stat {}: {e}", canon.display()))?;
        if file_meta.mode() & 0o022 != 0 {
            return Err(format!(
                "refusing group/world-writable xray binary: {}",
                canon.display()
            ));
        }
        let parent = canon
            .parent()
            .ok_or_else(|| format!("xray binary has no parent dir: {}", canon.display()))?;
        let parent_meta = std::fs::metadata(parent)
            .map_err(|e| format!("failed to stat parent {}: {e}", parent.display()))?;
        if parent_meta.mode() & 0o022 != 0 {
            return Err(format!(
                "refusing xray binary in group/world-writable dir: {}",
                parent.display()
            ));
        }
        if nix::unistd::geteuid().is_root() && (file_meta.uid() != 0 || parent_meta.uid() != 0) {
            return Err(format!(
                "refusing non-root xray binary or parent dir: {}",
                canon.display()
            ));
        }
    }

    #[cfg(windows)]
    {
        let roots = trusted_windows_xray_roots(_bin_dir);
        if !roots.iter().any(|root| path_starts_with_root_ci(&canon, root)) {
            return Err(format!(
                "refusing xray binary outside trusted bin/Program Files directories: {}",
                canon.display()
            ));
        }
    }

    Ok(canon)
}

/// Resolves and validates the Xray binary path: explicit config, then `bin_dir` /
/// system directories, then `PATH`. Never loads binaries from mutable `data_dir`.
/// Returns `None` when nothing valid is found.
pub fn xray_binary_path(configured: &str, _data_dir: &Path, bin_dir: &Path) -> Option<String> {
    let try_validate = |candidate: &Path| -> Option<String> {
        validate_xray_binary_path(candidate, bin_dir)
            .ok()
            .map(|canon| canon.to_string_lossy().into_owned())
    };

    if !configured.is_empty() {
        let path = Path::new(configured);
        if let Some(valid) = try_validate(path) {
            return Some(valid);
        }
        #[cfg(windows)]
        {
            if !configured.to_ascii_lowercase().ends_with(".exe") {
                let with_exe = PathBuf::from(format!("{configured}.exe"));
                if let Some(valid) = try_validate(&with_exe) {
                    return Some(valid);
                }
            }
        }
        if path.is_absolute() || configured.contains('/') || configured.contains('\\') {
            return None;
        }
        if let Some(valid) = try_validate(&bin_dir.join(configured)) {
            return Some(valid);
        }
        #[cfg(windows)]
        {
            if !configured.to_ascii_lowercase().ends_with(".exe") {
                if let Some(valid) = try_validate(&bin_dir.join(format!("{configured}.exe"))) {
                    return Some(valid);
                }
            }
        }
        if let Some(resolved) = find_in_path(configured) {
            return try_validate(&resolved);
        }
        return None;
    }

    #[cfg(windows)]
    {
        // 1. bin_dir (xray-rust.exe, xray.exe, xray-rust, xray)
        let candidates_bin = [
            bin_dir.join(format!("{XRAY_BINARY_NAME}.exe")),
            bin_dir.join("xray.exe"),
            bin_dir.join(XRAY_BINARY_NAME),
            bin_dir.join("xray"),
        ];
        for c in &candidates_bin {
            if let Some(valid) = try_validate(c) {
                return Some(valid);
            }
        }

        // 2. %ProgramFiles%\Portmaster\xray-rust.exe and xray.exe
        //    %ProgramFiles%\v2rayN\bin\xray\xray.exe
        //    %ProgramFiles%\Xray\xray.exe
        let mut program_files_dirs = Vec::new();
        for var in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"] {
            if let Some(pf) = std::env::var_os(var) {
                let p = PathBuf::from(pf);
                if !program_files_dirs.contains(&p) {
                    program_files_dirs.push(p);
                }
            }
        }
        if program_files_dirs.is_empty() {
            program_files_dirs.push(PathBuf::from(r"C:\Program Files"));
        }

        for pf in &program_files_dirs {
            let candidates = [
                pf.join("Portmaster").join(format!("{XRAY_BINARY_NAME}.exe")),
                pf.join("Portmaster").join("xray.exe"),
                pf.join("v2rayN").join("bin").join("xray").join("xray.exe"),
                pf.join("Xray").join("xray.exe"),
            ];
            for c in &candidates {
                if let Some(valid) = try_validate(c) {
                    return Some(valid);
                }
            }
        }

        // 3. PATH check (must resolve to bin_dir or Program Files)
        for name in [XRAY_BINARY_NAME, "xray"] {
            if let Some(resolved) = find_in_path(name) {
                if let Some(valid) = try_validate(&resolved) {
                    return Some(valid);
                }
            }
        }
    }

    #[cfg(not(windows))]
    {
        for c in [bin_dir.join(XRAY_BINARY_NAME), bin_dir.join("xray")] {
            if let Some(valid) = try_validate(&c) {
                return Some(valid);
            }
        }
        const KNOWN_PATHS: &[&str] = &[
            "/opt/v2rayn-bin/bin/xray/xray",
            "/usr/bin/xray",
            "/usr/local/bin/xray",
            "/opt/xray-rust/xray-rust",
            "/usr/bin/xray-rust",
            "/usr/local/bin/xray-rust",
        ];
        for &known in KNOWN_PATHS {
            if let Some(valid) = try_validate(Path::new(known)) {
                return Some(valid);
            }
        }
        for name in ["xray", XRAY_BINARY_NAME] {
            if let Some(resolved) = find_in_path(name) {
                if let Some(valid) = try_validate(&resolved) {
                    return Some(valid);
                }
            }
        }
    }

    None
}

/// Resolves the binary path: explicit config, then standard locations, then PATH.
pub fn resolve_binary(configured: &str, data_dir: &Path, bin_dir: &Path) -> Option<String> {
    xray_binary_path(configured, data_dir, bin_dir)
}

/// Current time as Unix seconds.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

/// Validates a custom geodata HTTPS URL (rejects non-HTTPS and local hosts).
pub fn validate_geodata_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Error::InvalidRequest("geodata URL is empty".to_string()));
    }
    if trimmed.chars().any(char::is_whitespace) || !trimmed.starts_with("https://") {
        return Err(Error::InvalidRequest(
            "geodata URL must use https:// without whitespace".to_string(),
        ));
    }
    let uri: http::Uri = trimmed
        .parse()
        .map_err(|e| Error::InvalidRequest(format!("invalid geodata URL: {e}")))?;
    let host = uri
        .host()
        .ok_or_else(|| Error::InvalidRequest("geodata URL is missing host".to_string()))?
        .to_ascii_lowercase();
    if host.is_empty()
        || host == "localhost"
        || host == "::1"
        || host == "[::1]"
        || host.starts_with("127.")
        || host == "0.0.0.0"
    {
        return Err(Error::InvalidRequest(format!(
            "refusing local geodata host: {host}"
        )));
    }
    Ok(trimmed.to_string())
}

struct GeodataPresetSpec {
    geoip_repo: &'static str,
    geoip_asset: &'static str,
    geosite_repo: &'static str,
    geosite_asset: &'static str,
}

fn geodata_preset_spec(source: &str) -> GeodataPresetSpec {
    match source.trim().to_ascii_lowercase().as_str() {
        "runetfreedom" => GeodataPresetSpec {
            geoip_repo: "runetfreedom/russia-v2ray-rules-dat",
            geoip_asset: "geoip.dat",
            geosite_repo: "runetfreedom/russia-v2ray-rules-dat",
            geosite_asset: "geosite.dat",
        },
        "v2fly" => GeodataPresetSpec {
            geoip_repo: "v2fly/geoip",
            geoip_asset: "geoip.dat",
            geosite_repo: "v2fly/domain-list-community",
            geosite_asset: "dlc.dat",
        },
        "metacubex" => GeodataPresetSpec {
            geoip_repo: "MetaCubeX/meta-rules-dat",
            geoip_asset: "geoip.dat",
            geosite_repo: "MetaCubeX/meta-rules-dat",
            geosite_asset: "geosite.dat",
        },
        _ => GeodataPresetSpec {
            geoip_repo: GEODATA_REPO,
            geoip_asset: "geoip.dat",
            geosite_repo: GEODATA_REPO,
            geosite_asset: "geosite.dat",
        },
    }
}

/// Validates a GitHub `owner/repo` slug strictly so user config cannot inject
/// path traversal or URL query/fragment characters.
fn is_valid_github_repo(repo: &str) -> bool {
    let Some((owner, name)) = repo.split_once('/') else {
        return false;
    };
    if owner.is_empty() || name.is_empty() || name.contains('/') {
        return false;
    }
    let valid_seg = |seg: &str| {
        seg != "."
            && seg != ".."
            && seg
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    };
    valid_seg(owner) && valid_seg(name)
}

/// Returns the raw binary release asset name (`VLOD-ZDOV/xray-rs` style) for
/// the current OS/architecture, or `None` when unsupported.
fn xray_raw_asset_name() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("xray-linux-amd64"),
        ("linux", "aarch64") => Some("xray-linux-arm64"),
        ("windows", "x86_64") => Some("xray-windows-amd64.exe"),
        ("windows", "aarch64") => Some("xray-windows-arm64.exe"),
        ("macos", "x86_64") => Some("xray-macos-amd64"),
        ("macos", "aarch64") => Some("xray-macos-arm64"),
        _ => None,
    }
}

/// Returns the zip archive release asset name (`XTLS/Xray-core` style) for
/// the current OS/architecture, or `None` when unsupported.
fn xray_zip_asset_name() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("Xray-linux-64.zip"),
        ("linux", "aarch64") => Some("Xray-linux-arm64-v8a.zip"),
        ("windows", "x86_64") => Some("Xray-windows-64.zip"),
        ("windows", "aarch64") => Some("Xray-windows-arm64-v8a.zip"),
        _ => None,
    }
}

/// Selects the release asset matching the current platform from `assets`
/// `(name, sha256_digest)`, preferring raw binaries (`xray-rs`) and falling
/// back to zip archives (`Xray-core`). Returns `(name, digest, is_zip)`.
fn select_xray_asset(assets: &[(String, String)]) -> Option<(String, String, bool)> {
    select_xray_asset_for(assets, xray_raw_asset_name(), xray_zip_asset_name())
}

fn select_xray_asset_for(
    assets: &[(String, String)],
    raw_name: Option<&str>,
    zip_name: Option<&str>,
) -> Option<(String, String, bool)> {
    if let Some(target) = raw_name {
        if let Some((name, digest)) = assets.iter().find(|(name, _)| name == target) {
            return Some((name.clone(), digest.clone(), false));
        }
    }
    if let Some(target) = zip_name {
        if let Some((name, digest)) = assets.iter().find(|(name, _)| name == target) {
            return Some((name.clone(), digest.clone(), true));
        }
    }
    None
}

/// Runs `<binary> version` with a three-second budget and extracts the first
/// dotted numeric version from its output. Used as a fallback when no install
/// stamp exists (manual or legacy installs).
fn installed_binary_version(binary: &str, bin_dir: &Path) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    if binary.is_empty() {
        return None;
    }
    let resolved = if Path::new(binary).is_file() {
        PathBuf::from(binary)
    } else if !binary.contains('/') && !binary.contains('\\') {
        find_in_path(binary)?
    } else {
        return None;
    };
    let validated = validate_xray_binary_path(&resolved, bin_dir).ok()?;
    let mut cmd = Command::new(&validated);
    cmd.arg("version")
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().ok()?;
    let stdout = child.stdout.take()?;
    // Drain stdout concurrently so verbose binary output cannot fill the OS pipe buffer before exit.
    let reader_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = Read::take(stdout, 64 * 1024).read_to_end(&mut buf);
        String::from_utf8_lossy(&buf).into_owned()
    });
    let started = Instant::now();
    loop {
        match child.try_wait().ok()? {
            Some(_) => break,
            None => {
                if started.elapsed() > Duration::from_secs(3) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
    let text = reader_handle.join().ok()?;
    extract_version(&text)
}

/// Extracts the first dotted numeric version (like `1.8.1` or `25.12.2`) from
/// a text, ignoring pre-release suffixes.
fn extract_version(text: &str) -> Option<String> {
    for token in text.split([
        ' ', '\t', '\n', '\r', '(', ')', ',', ':', '=', '[', ']', '{', '}',
    ]) {
        let Some(start) = token.find(|c: char| c.is_ascii_digit()) else {
            continue;
        };
        let candidate = token[start..].split('-').next().unwrap_or_default();
        let mut version = String::new();
        let mut valid = true;
        for (index, part) in candidate.split('.').enumerate() {
            if part.is_empty() || !part.chars().all(|c| c.is_ascii_digit()) {
                valid = false;
                break;
            }
            if index > 0 {
                version.push('.');
            }
            version.push_str(part);
        }
        if valid && version.matches('.').count() >= 1 {
            return Some(version);
        }
    }
    None
}

/// Compares a local binary version with a release tag, ignoring a leading
/// `v` and pre-release suffixes.
fn versions_equal(local: &str, tag: &str) -> bool {
    let local = local.trim().trim_start_matches('v');
    let tag = tag.trim().trim_start_matches('v');
    let local_core = local.split('-').next().unwrap_or(local);
    let tag_core = tag.split('-').next().unwrap_or(tag);
    !local_core.is_empty() && local_core == tag_core
}

/// The Xray integration service, owned by the core.
pub struct Xray {
    pub config: Arc<Config>,
    pub store: SubscriptionStore,
    pub manager: XrayManager,
    pub geoip: Arc<GeoIp>,
    /// Source of traffic statistics: real gRPC client when a stats port is
    /// configured, [`NoopTrafficStats`] otherwise.
    pub stats: Arc<dyn StatsService>,
    pub data_dir: PathBuf,
    pub bin_dir: PathBuf,
    /// Additional node IDs requested by per-app `spn/xrayNodeId` overrides.
    extra_node_ids: RwLock<Vec<String>>,
    /// Cached result of the last `check_updates` call (timestamp, value).
    update_cache: std::sync::Mutex<Option<(i64, Value)>>,
    /// Serializes connect/disconnect transitions and config persistence.
    connect_op_lock: Mutex<()>,
}

impl Xray {
    /// Creates the service. A missing or disabled binary is only a warning:
    /// construction never fails because of it.
    pub fn new(
        config: &Arc<Config>,
        databases: &Arc<Databases>,
        geoip: Arc<GeoIp>,
        data_dir: PathBuf,
        bin_dir: PathBuf,
    ) -> Arc<Xray> {
        Self::new_with_pid(
            config,
            databases,
            geoip,
            data_dir,
            bin_dir,
            Arc::new(AtomicU32::new(0)),
        )
    }

    /// Creates the Xray service sharing a caller-owned `active_pid` atomic slot.
    pub fn new_with_pid(
        config: &Arc<Config>,
        databases: &Arc<Databases>,
        geoip: Arc<GeoIp>,
        data_dir: PathBuf,
        bin_dir: PathBuf,
        active_pid: Arc<AtomicU32>,
    ) -> Arc<Xray> {
        Self::new_with_pid_and_ports(
            config,
            databases,
            geoip,
            data_dir,
            bin_dir,
            active_pid,
            Arc::new(RwLock::new(HashMap::new())),
        )
    }

    /// Creates the Xray service sharing caller-owned `active_pid` and per-app `node_ports` state.
    pub fn new_with_pid_and_ports(
        config: &Arc<Config>,
        databases: &Arc<Databases>,
        geoip: Arc<GeoIp>,
        data_dir: PathBuf,
        bin_dir: PathBuf,
        active_pid: Arc<AtomicU32>,
        node_ports: Arc<RwLock<HashMap<String, u16>>>,
    ) -> Arc<Xray> {
        let configured_binary = {
            let b = config.get_as_string(CFG_XRAY_BINARY_NAMESPACED, "")();
            if b.is_empty() {
                config.get_as_string(CFG_XRAY_BINARY, "")()
            } else {
                b
            }
        };
        let binary = resolve_binary(&configured_binary, &data_dir, &bin_dir)
            .or_else(|| {
                if configured_binary.is_empty() {
                    None
                } else {
                    tracing::warn!(
                        configured = %configured_binary,
                        "xray: configured binary unavailable or untrusted; falling back to auto-detect"
                    );
                    let fallback = resolve_binary("", &data_dir, &bin_dir);
                    if fallback.is_some() {
                        if let Err(error) = config.set_config_option(
                            CFG_XRAY_BINARY_NAMESPACED,
                            serde_json::Value::String(String::new()),
                        ) {
                            tracing::warn!(%error, "xray: failed to reset xray/binary option on fallback");
                        }
                    }
                    fallback
                }
            })
            .unwrap_or_default();
        let stats_port = config
            .get_as_int(CFG_XRAY_STATS_PORT, i64::from(DEFAULT_STATS_PORT))()
            .clamp(0, u16::MAX as i64) as u16;
        let stats: Arc<dyn StatsService> = if stats_port == 0 {
            Arc::new(NoopTrafficStats)
        } else {
            Arc::new(GrpcStats::new(stats_port))
        };

        Arc::new(Xray {
            config: Arc::clone(config),
            store: SubscriptionStore::new(databases)
                .expect("register xray database"),
            manager: XrayManager::system_in_bin_dir_with_ports(
                binary,
                data_dir.clone(),
                bin_dir.clone(),
                stats_port,
                active_pid,
                node_ports,
            ),
            geoip,
            stats,
            data_dir,
            bin_dir,
            extra_node_ids: RwLock::new(Vec::new()),
            update_cache: std::sync::Mutex::new(None),
            connect_op_lock: Mutex::new(()),
        })
    }

    /// Shared lock-free atomic holding the active Xray child PID (`0` when stopped).
    pub fn active_pid_atomic(&self) -> Arc<AtomicU32> {
        self.manager.active_pid_atomic()
    }

    /// Returns the shared extra-node port map (`node_id -> local inbound port`).
    pub fn node_ports_map(&self) -> Arc<RwLock<HashMap<String, u16>>> {
        self.manager.node_ports_map()
    }

    /// Creates a service with an injectable process adapter, for tests.
    /// Stats fall back to the no-op source unless [`Xray::with_adapter_and_stats`] is used.
    pub fn with_adapter(
        config: &Arc<Config>,
        databases: &Arc<Databases>,
        geoip: Arc<GeoIp>,
        data_dir: PathBuf,
        binary: String,
        adapter: Box<dyn ProcessAdapter>,
    ) -> Arc<Xray> {
        Self::with_adapter_and_stats(
            config,
            databases,
            geoip,
            data_dir,
            binary,
            adapter,
            Arc::new(NoopTrafficStats),
        )
    }

    /// Like [`Xray::with_adapter`], with an injectable traffic stats source.
    pub fn with_adapter_and_stats(
        config: &Arc<Config>,
        databases: &Arc<Databases>,
        geoip: Arc<GeoIp>,
        data_dir: PathBuf,
        binary: String,
        adapter: Box<dyn ProcessAdapter>,
        stats: Arc<dyn StatsService>,
    ) -> Arc<Xray> {
        let bin_dir = data_dir.join("bin");
        Arc::new(Xray {
            config: Arc::clone(config),
            store: SubscriptionStore::new(databases)
                .expect("register xray database"),
            manager: XrayManager::with_stats_port(binary, data_dir.clone(), adapter, 0),
            geoip,
            stats,
            data_dir,
            bin_dir,
            extra_node_ids: RwLock::new(Vec::new()),
            update_cache: std::sync::Mutex::new(None),
            connect_op_lock: Mutex::new(()),
        })
    }

    /// Shared HTTP client with connect/global timeouts for GitHub & geodata fetches.
    fn http_agent() -> ureq::Agent {
        use std::time::Duration;
        let cfg = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_global(Some(Duration::from_secs(180)))
            .build();
        ureq::Agent::new_with_config(cfg)
    }

    /// Returns the tag and the SHA-256 digests GitHub publishes for the assets
    /// of the latest release of `repo` (retries transient failures up to 3 times).
    fn latest_release(agent: &ureq::Agent, repo: &str) -> Result<(String, Vec<(String, String)>)> {
        use std::io::Read;
        let url = format!("https://api.github.com/repos/{repo}/releases/latest");
        let mut last_err = None;
        let mut response_opt = None;
        for attempt in 0..3 {
            match agent
                .get(&url)
                .header("User-Agent", "Portmaster-Rust")
                .header("Accept", "application/vnd.github+json")
                .call()
            {
                Ok(resp) => {
                    response_opt = Some(resp);
                    break;
                }
                Err(e) => {
                    last_err = Some(e);
                    if attempt < 2 {
                        std::thread::sleep(std::time::Duration::from_millis(600 * (attempt + 1) as u64));
                    }
                }
            }
        }
        let mut response = response_opt.ok_or_else(|| {
            Error::Fetch(format!(
                "failed to fetch {repo} release metadata: {}",
                last_err.map(|e| e.to_string()).unwrap_or_default()
            ))
        })?;
        let mut body = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(2 * 1024 * 1024)
            .read_to_end(&mut body)
            .map_err(|e| Error::Fetch(format!("failed to read {repo} release metadata: {e}")))?;
        let release: serde_json::Value = serde_json::from_slice(&body)
            .map_err(|e| Error::Fetch(format!("invalid {repo} release metadata: {e}")))?;
        let tag = release
            .get("tag_name")
            .and_then(|tag| tag.as_str())
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .ok_or_else(|| Error::Fetch(format!("missing tag_name in {repo} release metadata")))?
            .to_string();
        let mut assets = Vec::new();
        if let Some(list) = release.get("assets").and_then(|assets| assets.as_array()) {
            for asset in list {
                let Some(name) = asset.get("name").and_then(|name| name.as_str()) else {
                    continue;
                };
                let digest = match asset.get("digest").and_then(|digest| digest.as_str()) {
                    Some(digest) => {
                        let Some(hex_digest) = digest.strip_prefix("sha256:") else {
                            return Err(Error::Fetch(format!(
                                "unsupported digest for {name}: {digest}"
                            )));
                        };
                        hex_digest.to_string()
                    }
                    None => String::new(),
                };
                assets.push((name.to_string(), digest));
            }
        }
        Ok((tag, assets))
    }

    fn download_https_payload(
        agent: &ureq::Agent,
        url: &str,
        label: &str,
        max_size: u64,
    ) -> Result<(Vec<u8>, String)> {
        use std::io::Read;

        let mut last_err: Option<Error> = None;
        for attempt in 0..3 {
            let call_res = agent
                .get(url)
                .header("User-Agent", "Portmaster-Rust")
                .call()
                .map_err(|e| Error::Fetch(format!("failed to download {label}: {e}")));
            match call_res {
                Ok(mut response) => {
                    let mut payload = Vec::new();
                    match response
                        .body_mut()
                        .as_reader()
                        .take(max_size + 1)
                        .read_to_end(&mut payload)
                    {
                        Ok(_) => {
                            if payload.len() as u64 > max_size || payload.is_empty() {
                                return Err(Error::Process(format!(
                                    "{label} archive/file size out of bounds"
                                )));
                            }
                            let actual = hex::encode(Sha256::digest(&payload));
                            return Ok((payload, actual));
                        }
                        Err(e) => {
                            last_err = Some(Error::Process(format!(
                                "failed to read {label} payload: {e}"
                            )));
                        }
                    }
                }
                Err(e) => {
                    last_err = Some(e);
                }
            }
            if attempt < 2 {
                std::thread::sleep(std::time::Duration::from_millis(600 * (attempt + 1) as u64));
            }
        }
        Err(last_err.unwrap_or_else(|| Error::Fetch(format!("failed to download {label}"))))
    }

    /// Downloads a specific tagged release asset and verifies its SHA-256
    /// digest against `expected_digest` (when non-empty).
    fn download_tagged_verified_asset(
        agent: &ureq::Agent,
        repo: &str,
        tag: &str,
        asset_name: &str,
        expected_digest: &str,
        max_size: u64,
    ) -> Result<(Vec<u8>, String)> {
        let download_url = format!("https://github.com/{repo}/releases/download/{tag}/{asset_name}");
        let (payload, actual) = Self::download_https_payload(agent, &download_url, asset_name, max_size)?;
        if !expected_digest.is_empty() && !actual.eq_ignore_ascii_case(expected_digest) {
            return Err(Error::Process(format!(
                "{asset_name} checksum mismatch: expected {expected_digest}, got {actual}"
            )));
        }
        Ok((payload, actual))
    }

    /// Fallback download when GitHub API `releases/latest` is rate-limited or unreachable:
    /// downloads the raw asset from `releases/latest/download/<asset>` alongside `<asset>.sha256`.
    fn download_latest_raw_sidecar(
        agent: &ureq::Agent,
        repo: &str,
        asset_name: &str,
        max_size: u64,
    ) -> Result<(String, Vec<u8>, String)> {
        let base = format!("https://github.com/{repo}/releases/latest/download/{asset_name}");
        let (sha_bytes, _) = Self::download_https_payload(
            agent,
            &format!("{base}.sha256"),
            &format!("{asset_name}.sha256"),
            4096,
        )?;
        let sha_text = String::from_utf8_lossy(&sha_bytes);
        let expected_digest = sha_text
            .split(|c: char| !c.is_ascii_hexdigit())
            .find(|tok| tok.len() == 64)
            .ok_or_else(|| {
                Error::Fetch(format!("invalid SHA-256 sidecar format for {asset_name}"))
            })?
            .to_ascii_lowercase();
        let (payload, actual) = Self::download_https_payload(agent, &base, asset_name, max_size)?;
        if !actual.eq_ignore_ascii_case(&expected_digest) {
            return Err(Error::Process(format!(
                "{asset_name} checksum mismatch: expected {expected_digest}, got {actual}"
            )));
        }
        Ok(("latest".to_string(), payload, actual))
    }

    /// Atomically replaces `final_path` with `tmp_path`, handling Windows file/AV locks.
    fn install_binary_atomic(
        &self,
        tmp_path: &Path,
        final_path: &Path,
    ) -> Result<()> {
        if self.is_connected() {
            self.manager.stop();
        }
        #[cfg(windows)]
        let rename_err = {
            let mut last_err = None;
            for attempt in 0..10 {
                match std::fs::rename(tmp_path, final_path) {
                    Ok(()) => return Ok(()),
                    Err(err) => {
                        last_err = Some(err);
                        // Windows Defender or lingering child handles can briefly lock the target exe.
                        if attempt == 2 && final_path.exists() {
                            let backup_old = final_path.with_extension("exe.old");
                            if let Err(err) = std::fs::remove_file(&backup_old) {
                                if err.kind() != std::io::ErrorKind::NotFound {
                                    tracing::warn!(%err, path = %backup_old.display(), "xray: failed to remove previous backup binary");
                                }
                            }
                            if std::fs::rename(final_path, &backup_old).is_ok()
                                && std::fs::rename(tmp_path, final_path).is_ok()
                            {
                                if let Err(err) = std::fs::remove_file(&backup_old) {
                                    if err.kind() != std::io::ErrorKind::NotFound {
                                        tracing::warn!(%err, path = %backup_old.display(), "xray: failed to remove backup binary");
                                    }
                                }
                                return Ok(());
                            }
                        }
                        std::thread::sleep(std::time::Duration::from_millis(250));
                    }
                }
            }
            last_err
        };
        #[cfg(not(windows))]
        let rename_err = match std::fs::rename(tmp_path, final_path) {
            Ok(()) => return Ok(()),
            Err(err) => Some(err),
        };
        if let Err(err) = std::fs::remove_file(tmp_path) {
            if err.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(%err, path = %tmp_path.display(), "xray: failed to clean up temporary binary");
            }
        }
        Err(Error::Process(format!(
            "failed to install binary {}: {}",
            final_path.display(),
            rename_err.map(|e| e.to_string()).unwrap_or_default()
        )))
    }

    /// Downloads the latest xray-rust binary from the configured GitHub
    /// repository (`VLOD-ZDOV/xray-rs` by default, supporting raw binaries and
    /// zip archives), verifies its SHA-256 digest, installs it atomically into
    /// `<bin-dir>/xray-rust`, and updates the manager.
    pub fn download_and_install_binary(self: &Arc<Self>) -> Result<String> {
        use std::io::Read;

        let was_connected = self.is_connected();

        if xray_raw_asset_name().is_none() && xray_zip_asset_name().is_none() {
            return Err(Error::Process(format!(
                "unsupported OS/architecture for Xray download: {} {}",
                std::env::consts::OS,
                std::env::consts::ARCH
            )));
        }

        let repo = self.binary_repo();
        let agent = Self::http_agent();
        let (release_tag, asset_name, payload, asset_digest, is_zip) =
            match Self::latest_release(&agent, &repo) {
                Ok((tag, assets)) => {
                    let (asset_name, expected_digest, is_zip) =
                        select_xray_asset(&assets).ok_or_else(|| {
                            Error::Fetch(format!(
                                "no compatible xray asset with sha256 digest in {repo} ({tag})"
                            ))
                        })?;
                    tracing::info!(%asset_name, %repo, release_tag = %tag, "downloading xray-rust release binary");
                    let (payload, asset_digest) = Self::download_tagged_verified_asset(
                        &agent,
                        &repo,
                        &tag,
                        &asset_name,
                        &expected_digest,
                        128 * 1024 * 1024,
                    )?;
                    (tag, asset_name, payload, asset_digest, is_zip)
                }
                Err(api_err) => {
                    if let Some(raw_asset) = xray_raw_asset_name() {
                        tracing::warn!(%api_err, %repo, "github API release metadata failed; trying latest/download sidecar");
                        let (tag, payload, asset_digest) = Self::download_latest_raw_sidecar(
                            &agent,
                            &repo,
                            raw_asset,
                            128 * 1024 * 1024,
                        )?;
                        (tag, raw_asset.to_string(), payload, asset_digest, false)
                    } else {
                        return Err(api_err);
                    }
                }
            };

        let inner_binary_name = if cfg!(windows) { "xray.exe" } else { "xray" };
        let target_binary_name = if cfg!(windows) { "xray-rust.exe" } else { "xray-rust" };

        let mut geoip_bytes: Option<Vec<u8>> = None;
        let mut geosite_bytes: Option<Vec<u8>> = None;

        let binary_data = if is_zip {
            let cursor = std::io::Cursor::new(payload);
            let mut archive = zip::ZipArchive::new(cursor)
                .map_err(|e| Error::Process(format!("failed to parse zip archive: {e}")))?;

            let mut extracted: Option<Vec<u8>> = None;
            for i in 0..archive.len() {
                let mut file = archive
                    .by_index(i)
                    .map_err(|e| Error::Process(format!("failed to inspect zip entry: {e}")))?;
                let raw_name = match file.name() {
                    Ok(n) => n.to_string(),
                    Err(_) => continue,
                };
                if raw_name == inner_binary_name || raw_name.ends_with(&format!("/{inner_binary_name}")) {
                    const MAX_BIN: u64 = 128 * 1024 * 1024;
                    if file.size() > MAX_BIN {
                        return Err(Error::Process("Xray binary inside archive is too large".to_string()));
                    }
                    let mut buf = Vec::new();
                    Read::take(&mut file, MAX_BIN + 1)
                        .read_to_end(&mut buf)
                        .map_err(|e| Error::Process(format!("failed to extract binary: {e}")))?;
                    if buf.len() as u64 > MAX_BIN {
                        return Err(Error::Process("Xray binary inside archive is too large".to_string()));
                    }
                    extracted = Some(buf);
                } else if raw_name == "geoip.dat" || raw_name.ends_with("/geoip.dat") {
                    const MAX_DAT: u64 = 64 * 1024 * 1024;
                    if file.size() > MAX_DAT {
                        return Err(Error::Process("Xray geoip.dat is too large".to_string()));
                    }
                    let mut buf = Vec::new();
                    Read::take(&mut file, MAX_DAT + 1)
                        .read_to_end(&mut buf)
                        .map_err(|e| Error::Process(format!("failed to extract geoip.dat: {e}")))?;
                    if buf.len() as u64 > MAX_DAT {
                        return Err(Error::Process("Xray geoip.dat is too large".to_string()));
                    }
                    geoip_bytes = Some(buf);
                } else if raw_name == "geosite.dat" || raw_name.ends_with("/geosite.dat") {
                    const MAX_DAT: u64 = 64 * 1024 * 1024;
                    if file.size() > MAX_DAT {
                        return Err(Error::Process("Xray geosite.dat is too large".to_string()));
                    }
                    let mut buf = Vec::new();
                    Read::take(&mut file, MAX_DAT + 1)
                        .read_to_end(&mut buf)
                        .map_err(|e| Error::Process(format!("failed to extract geosite.dat: {e}")))?;
                    if buf.len() as u64 > MAX_DAT {
                        return Err(Error::Process("Xray geosite.dat is too large".to_string()));
                    }
                    geosite_bytes = Some(buf);
                }
            }

            extracted.ok_or_else(|| {
                Error::Process(format!("'{inner_binary_name}' binary not found inside {asset_name}"))
            })?
        } else {
            payload
        };

        // Install the Xray binary into trusted `bin_dir` and keep mutable geodata/configs in `data_dir/xray`.
        std::fs::create_dir_all(&self.bin_dir).map_err(|e| {
            Error::Process(format!("failed to create bin dir {}: {e}", self.bin_dir.display()))
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&self.bin_dir, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| Error::Process(format!("failed to secure bin dir: {e}")))?;
        }
        let xray_dir = self.data_dir.join("xray");
        std::fs::create_dir_all(&xray_dir)
            .map_err(|e| Error::Process(format!("failed to create dir {}: {e}", xray_dir.display())))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&xray_dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| Error::Process(format!("failed to secure xray dir: {e}")))?;
        }

        let final_path = self.bin_dir.join(target_binary_name);
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = self.bin_dir.join(format!(
            "{target_binary_name}.tmp.{}.{seq}",
            std::process::id()
        ));
        std::fs::write(&tmp_path, &binary_data)
            .map_err(|e| Error::Process(format!("failed to write binary {}: {e}", tmp_path.display())))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Err(e) = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o755)) {
                let _ = std::fs::remove_file(&tmp_path);
                return Err(Error::Process(format!("failed to mark binary executable: {e}")));
            }
        }
        self.install_binary_atomic(&tmp_path, &final_path)?;
        // Clean legacy binary from mutable data_dir/xray if an older version placed it there.
        let legacy_binary = xray_dir.join(target_binary_name);
        if legacy_binary.exists() {
            let _ = std::fs::remove_file(&legacy_binary);
        }

        if let Some(geoip) = geoip_bytes {
            let p = xray_dir.join("geoip.dat");
            if let Err(err) = std::fs::write(&p, geoip) {
                tracing::warn!(%err, path = %p.display(), "xray: failed to write bundled geoip.dat");
            }
        }
        if let Some(geosite) = geosite_bytes {
            let p = xray_dir.join("geosite.dat");
            if let Err(err) = std::fs::write(&p, geosite) {
                tracing::warn!(%err, path = %p.display(), "xray: failed to write bundled geosite.dat");
            }
        }

        let path_str = final_path.to_string_lossy().into_owned();
        tracing::info!(path = %path_str, "Xray binary successfully installed");

        // Record install metadata so `check_updates` can compare hashes later.
        let binary_sha = hex::encode(Sha256::digest(&binary_data));
        let meta = json!({
            "repo": repo,
            "tag": release_tag,
            "asset": asset_name,
            "digest": asset_digest,
            "binarySha256": binary_sha,
            "isZip": is_zip,
            "installedAt": now(),
        });
        let meta_path = self.data_dir.join("xray/.binary_meta.json");
        if let Err(err) = std::fs::write(
            &meta_path,
            serde_json::to_vec_pretty(&meta).unwrap_or_default(),
        ) {
            tracing::warn!(%err, path = %meta_path.display(), "xray: failed to write binary metadata");
        }

        self.manager.set_binary(path_str.clone());
        // Persist "" (auto-detect, which always resolves bin_dir/xray-rust first and is valid in possible_values).
        if let Err(err) = self
            .config
            .set_config_option(CFG_XRAY_BINARY_NAMESPACED, serde_json::Value::String(String::new()))
        {
            tracing::warn!(%err, "xray: failed to persist xray/binary auto-detect option");
        }
        if !self.config.get_as_string(CFG_XRAY_BINARY, "")().is_empty() {
            if let Err(err) = self
                .config
                .set_config_option(CFG_XRAY_BINARY, serde_json::Value::String(String::new()))
            {
                tracing::warn!(%err, "xray: failed to clear legacy xray binary option");
            }
        }
        if let Err(err) = self
            .config
            .set_config_option(CFG_XRAY_ENABLE, serde_json::Value::Bool(true))
        {
            tracing::warn!(%err, "xray: failed to enable xray/enable option");
        }
        if let Ok(mut cache) = self.update_cache.lock() {
            *cache = None;
        }
        if was_connected {
            if let Err(error) = self.connect_last() {
                tracing::warn!(%error, "xray: failed to reload after binary update");
            }
        }

        Ok(path_str)
    }

    pub fn geodata_source(&self) -> String {
        let raw = self
            .config
            .get_as_string(CFG_XRAY_GEODATA_SOURCE, DEFAULT_GEODATA_SOURCE)();
        let norm = raw.trim().to_ascii_lowercase();
        match norm.as_str() {
            "loyalsoldier" | "runetfreedom" | "v2fly" | "metacubex" | "custom" => norm,
            _ => DEFAULT_GEODATA_SOURCE.to_string(),
        }
    }

    pub fn custom_geoip_url(&self) -> String {
        self.config.get_as_string(CFG_XRAY_GEOIP_URL, "")().trim().to_string()
    }

    pub fn custom_geosite_url(&self) -> String {
        self.config.get_as_string(CFG_XRAY_GEOSITE_URL, "")().trim().to_string()
    }

    /// Downloads the configured `geoip.dat` and `geosite.dat` rulesets into `<data-dir>/xray`.
    pub fn download_and_install_geodata(&self) -> Result<(String, String)> {
        self.download_and_install_geodata_with(None, None, None)
    }

    /// Downloads `geoip.dat` and `geosite.dat` using optional source/URL overrides.
    pub fn download_and_install_geodata_with(
        &self,
        source_override: Option<&str>,
        geoip_url_override: Option<&str>,
        geosite_url_override: Option<&str>,
    ) -> Result<(String, String)> {
        let xray_dir = self.data_dir.join("xray");
        std::fs::create_dir_all(&xray_dir)
            .map_err(|e| Error::Process(format!("failed to create dir {}: {e}", xray_dir.display())))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&xray_dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| Error::Process(format!("failed to secure xray dir: {e}")))?;
        }

        let source = source_override
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.geodata_source());
        let custom_geoip = geoip_url_override
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| self.custom_geoip_url());
        let custom_geosite = geosite_url_override
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| self.custom_geosite_url());

        let write_atomic = |name: &str, bytes: &[u8]| -> Result<String> {
            let final_path = xray_dir.join(name);
            let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let tmp_path = xray_dir.join(format!("{name}.tmp.{}.{seq}", std::process::id()));
            std::fs::write(&tmp_path, bytes)
                .map_err(|e| Error::Process(format!("failed to write {}: {e}", tmp_path.display())))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o644));
            }
            if let Err(e) = std::fs::rename(&tmp_path, &final_path) {
                let _ = std::fs::remove_file(&tmp_path);
                return Err(Error::Process(format!(
                    "failed to install {}: {e}",
                    final_path.display()
                )));
            }
            Ok(final_path.to_string_lossy().into_owned())
        };

        let agent = Self::http_agent();
        const MAX_DAT_SIZE: u64 = 64 * 1024 * 1024;

        let mut geoip_path = xray_dir.join("geoip.dat").to_string_lossy().into_owned();
        let mut geosite_path = xray_dir.join("geosite.dat").to_string_lossy().into_owned();
        let mut geoip_digest = String::new();
        let mut geosite_digest = String::new();
        let mut geo_tag = String::new();
        let mut repo_label = source.clone();

        if source == "custom" {
            if custom_geoip.is_empty() && custom_geosite.is_empty() {
                return Err(Error::InvalidRequest(
                    "enter at least one HTTPS URL for geoip.dat or geosite.dat".to_string(),
                ));
            }
            if !custom_geoip.is_empty() {
                let valid = validate_geodata_url(&custom_geoip)?;
                let (bytes, sha) = Self::download_https_payload(&agent, &valid, "geoip.dat", MAX_DAT_SIZE)?;
                geoip_path = write_atomic("geoip.dat", &bytes)?;
                geoip_digest = sha;
            }
            if !custom_geosite.is_empty() {
                let valid = validate_geodata_url(&custom_geosite)?;
                let (bytes, sha) = Self::download_https_payload(&agent, &valid, "geosite.dat", MAX_DAT_SIZE)?;
                geosite_path = write_atomic("geosite.dat", &bytes)?;
                geosite_digest = sha;
            }
        } else {
            let spec = geodata_preset_spec(&source);
            repo_label = if spec.geoip_repo == spec.geosite_repo {
                spec.geoip_repo.to_string()
            } else {
                format!("{}+{}", spec.geoip_repo, spec.geosite_repo)
            };

            let fetch_release_asset = |repo: &str, asset_name: &str| -> Result<(Vec<u8>, String, String)> {
                let (tag, assets) = Self::latest_release(&agent, repo)?;
                let expected = assets
                    .iter()
                    .find(|(name, _)| name == asset_name)
                    .map(|(_, digest)| digest.clone())
                    .ok_or_else(|| Error::Fetch(format!("no {asset_name} asset in {repo}")))?;
                // Check for a .sha256sum sidecar if GitHub API did not attach a digest.
                let expected = if expected.is_empty() {
                    let sum_name = format!("{asset_name}.sha256sum");
                    if assets.iter().any(|(name, _)| name == &sum_name) {
                        Self::download_tagged_verified_asset(&agent, repo, &tag, &sum_name, "", 16 * 1024)
                            .ok()
                            .and_then(|(b, _)| {
                                String::from_utf8_lossy(&b)
                                    .split_whitespace()
                                    .next()
                                    .filter(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()))
                                    .map(str::to_string)
                            })
                            .unwrap_or_default()
                    } else {
                        String::new()
                    }
                } else {
                    expected
                };
                let (bytes, sha) = Self::download_tagged_verified_asset(
                    &agent,
                    repo,
                    &tag,
                    asset_name,
                    &expected,
                    MAX_DAT_SIZE,
                )?;
                Ok((bytes, sha, tag))
            };

            let (geoip_bytes, sha_ip, tag_ip) = fetch_release_asset(spec.geoip_repo, spec.geoip_asset)?;
            let (geosite_bytes, sha_site, _tag_site) = fetch_release_asset(spec.geosite_repo, spec.geosite_asset)?;
            geoip_path = write_atomic("geoip.dat", &geoip_bytes)?;
            geosite_path = write_atomic("geosite.dat", &geosite_bytes)?;
            geoip_digest = sha_ip;
            geosite_digest = sha_site;
            geo_tag = tag_ip;
        }

        let ts = now().to_string();
        let geodata_stamp = xray_dir.join(".geodata_updated_at");
        if let Err(err) = std::fs::write(&geodata_stamp, ts.as_bytes()) {
            tracing::warn!(%err, path = %geodata_stamp.display(), "xray: failed to write geodata update timestamp");
        }
        let meta = json!({
            "source": source,
            "repo": repo_label,
            "tag": geo_tag,
            "geoipUrl": custom_geoip,
            "geositeUrl": custom_geosite,
            "geoipDigest": geoip_digest,
            "geositeDigest": geosite_digest,
            "updatedAt": now(),
        });
        let geodata_meta = xray_dir.join(".geodata_meta.json");
        if let Err(err) = std::fs::write(
            &geodata_meta,
            serde_json::to_vec_pretty(&meta).unwrap_or_default(),
        ) {
            tracing::warn!(%err, path = %geodata_meta.display(), "xray: failed to write geodata metadata");
        }
        if let Ok(mut cache) = self.update_cache.lock() {
            *cache = None;
        }
        tracing::info!(%source, %geoip_path, %geosite_path, "Xray GeoIP/GeoSite rulesets installed");
        Ok((geoip_path, geosite_path))
    }

    /// Refreshes `geoip.dat` / `geosite.dat` at most once per 24h alongside scheduled
    /// intelligence updates when Xray is enabled and geodata files or geo rules are used.
    pub fn maybe_update_geodata_if_due(self: &Arc<Self>) {
        if !self.is_enabled() {
            return;
        }
        let xray_dir = self.data_dir.join("xray");
        let has_geo_files = xray_dir.join("geoip.dat").is_file() || xray_dir.join("geosite.dat").is_file();
        let has_geo_rules = self
            .routing_rules()
            .iter()
            .any(|r| r.contains("geoip:") || r.contains("geosite:"));
        if !has_geo_files && !has_geo_rules {
            return;
        }
        let stamp_path = xray_dir.join(".geodata_updated_at");
        let last = std::fs::read_to_string(&stamp_path)
            .ok()
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(0);
        if now().saturating_sub(last) < 86_400 {
            return;
        }
        if let Err(error) = self.download_and_install_geodata() {
            tracing::warn!(%error, "xray: scheduled geodata update failed");
            return;
        }
        if self.is_connected() {
            if let Err(error) = self.connect_last() {
                tracing::warn!(%error, "xray: failed to reload after scheduled geodata update");
            }
        }
    }

    /// Returns the configured GitHub repository for the xray-rust binary.
    pub fn binary_repo(&self) -> String {
        let repo = self
            .config
            .get_as_string(CFG_XRAY_BINARY_REPO, DEFAULT_XRAY_BINARY_REPO)();
        let repo = repo.trim();
        if is_valid_github_repo(repo) {
            repo.to_string()
        } else {
            DEFAULT_XRAY_BINARY_REPO.to_string()
        }
    }

    /// Returns whether the xray-rust binary and geo databases should be
    /// updated automatically.
    pub fn auto_update_enabled(&self) -> bool {
        self.config.get_as_bool(CFG_XRAY_AUTO_UPDATE, false)()
    }

    /// Returns the speed-test payload URLs: the custom one when configured,
    /// otherwise the built-in defaults.
    pub fn speedtest_urls(&self) -> Vec<String> {
        let custom = self.config.get_as_string(CFG_XRAY_SPEEDTEST_URL, "")();
        let custom = custom.trim().to_string();
        if !custom.is_empty() {
            vec![custom]
        } else {
            DEFAULT_SPEEDTEST_URLS.iter().map(|url| url.to_string()).collect()
        }
    }

    /// Measures the latency to a stored node using the specified `mode` (`tcp`, `icmp`, or `http`).
    pub fn check_node_speed(&self, node_id: &str) -> Result<LatencyResult> {
        self.check_node_speed_with_mode(node_id, PingMode::Tcp)
    }

    /// Measures the latency to a stored node using `mode` (`tcp`, `icmp`, or `http`).
    pub fn check_node_speed_with_mode(
        &self,
        node_id: &str,
        mut mode: PingMode,
    ) -> Result<LatencyResult> {
        let node = self.store.get_node(node_id)?;
        // WireGuard is UDP-only, so TCP ping targets a closed TCP port on the WG endpoint.
        if matches!(node.protocol, crate::model::Protocol::Wireguard) && mode == PingMode::Tcp {
            mode = PingMode::Icmp;
        }
        if node.address.trim().is_empty() || node.port == 0 {
            return Err(Error::InvalidRequest(
                "node has no address or port to check".into(),
            ));
        }
        let active_proxy = if mode == PingMode::Http
            && self.is_connected()
            && self.store.active_node_id().as_deref() == Some(node_id)
        {
            self.manager
                .active_inbound()
                .map(|(p, proto)| (p, matches!(proto, InboundProtocol::Socks)))
        } else {
            None
        };
        Ok(speedtest::check_latency_with_mode(
            node.address.trim(),
            node.port,
            mode,
            3,
            std::time::Duration::from_millis(1500),
            active_proxy,
        ))
    }

    /// Measures the download throughput through the running Xray inbound
    /// proxy. Requires an active connection.
    pub fn run_speedtest(&self) -> Result<SpeedtestResult> {
        if !self.is_connected() {
            return Err(Error::Process(
                "Xray is not connected; connect to a node first".into(),
            ));
        }
        let (inbound_port, inbound) = self
            .manager
            .active_inbound()
            .ok_or_else(|| Error::Process("no active Xray inbound".into()))?;
        let urls = self.speedtest_urls();
        Ok(speedtest::speedtest_via_proxy(
            inbound_port,
            matches!(inbound, InboundProtocol::Socks),
            &urls,
            8 * 1024 * 1024,
            std::time::Duration::from_secs(8),
        ))
    }

    /// Reads a JSON metadata stamp file, returning `None` when missing or
    /// unreadable.
    fn read_meta_stamp(&self, name: &str) -> Option<Value> {
        let path = self.data_dir.join("xray").join(name);
        let raw = std::fs::read(&path).ok()?;
        serde_json::from_slice::<Value>(&raw).ok()
    }

    /// Computes the update status of the xray-rust binary and the geo
    /// databases by comparing SHA-256 hashes with the latest GitHub releases.
    /// Network errors are reported per item and never fail the whole check.
    fn compute_updates(&self) -> Value {
        let agent = Self::http_agent();
        let repo = self.binary_repo();
        let stamp = self.read_meta_stamp(".binary_meta.json");
        let installed = self.manager.binary_available();

        let mut binary = json!({
            "installed": installed,
            "repo": repo,
            "installedTag": stamp.as_ref().and_then(|s| s.get("tag")).and_then(|v| v.as_str()).unwrap_or(""),
            "latestTag": "",
            "updateAvailable": false,
            "status": "unknown",
            "error": "",
        });

        if installed {
            match Self::latest_release(&agent, &repo) {
                Ok((tag, assets)) => {
                    binary["latestTag"] = json!(tag);
                    match select_xray_asset(&assets) {
                        Some((asset_name, latest_digest, is_zip)) => {
                            if !is_zip {
                                // Raw binary releases (such as VLOD-ZDOV/xray-rs) allow direct
                                // SHA-256 verification against the installed executable on disk.
                                let local_path = self.manager.binary();
                                match std::fs::read(&local_path)
                                    .ok()
                                    .map(|bytes| hex::encode(Sha256::digest(&bytes)))
                                {
                                    Some(local_sha) => {
                                        let update = !local_sha.eq_ignore_ascii_case(&latest_digest);
                                        binary["updateAvailable"] = json!(update);
                                        binary["status"] = json!(if update {
                                            "update-available"
                                        } else {
                                            "up-to-date"
                                        });
                                    }
                                    None => {
                                        binary["status"] = json!("error");
                                        binary["error"] = json!("failed to read installed binary");
                                    }
                                }
                            } else {
                                let stamp_matches = stamp.as_ref().is_some_and(|s| {
                                    s.get("repo").and_then(|v| v.as_str()) == Some(repo.as_str())
                                        && s.get("asset").and_then(|v| v.as_str())
                                            == Some(asset_name.as_str())
                                });
                                let installed_digest = if stamp_matches {
                                    stamp
                                        .as_ref()
                                        .and_then(|s| s.get("digest"))
                                        .and_then(|v| v.as_str())
                                } else {
                                    None
                                };
                                if let Some(installed_digest) = installed_digest {
                                    let update =
                                        !installed_digest.eq_ignore_ascii_case(&latest_digest);
                                    binary["updateAvailable"] = json!(update);
                                    binary["status"] = json!(if update {
                                        "update-available"
                                    } else {
                                        "up-to-date"
                                    });
                                } else {
                                    // No matching install stamp (manual install or repo changed):
                                    // fall back to comparing `<binary> version` against the release tag.
                                    let local_version =
                                        installed_binary_version(&self.manager.binary(), &self.bin_dir);
                                    let repo_changed = stamp.as_ref().is_some_and(|s| {
                                        s.get("repo")
                                            .and_then(|v| v.as_str())
                                            .is_some_and(|r| r != repo)
                                    });
                                    let update = repo_changed
                                        || match local_version.as_deref() {
                                            Some(version) => !versions_equal(version, &tag),
                                            None => false,
                                        };
                                    binary["updateAvailable"] = json!(update);
                                    binary["status"] = json!(if update {
                                        "update-available"
                                    } else if local_version.is_some() {
                                        "up-to-date"
                                    } else {
                                        "unknown"
                                    });
                                }
                            }
                        }
                        None => {
                            binary["status"] = json!("unknown");
                            binary["error"] =
                                json!(format!("no compatible asset in latest release of {repo}"));
                        }
                    }
                }
                Err(error) => {
                    binary["status"] = json!("error");
                    binary["error"] = json!(error.to_string());
                }
            }
        } else {
            binary["updateAvailable"] = json!(true);
            binary["status"] = json!("missing");
        }

        // Geo databases: hash the local files and compare with the configured release preset.
        let xray_dir = self.data_dir.join("xray");
        let geo_source = self.geodata_source();
        let mut geodata = json!({
            "source": geo_source,
            "geoipUrl": self.custom_geoip_url(),
            "geositeUrl": self.custom_geosite_url(),
            "geoip": { "installed": false, "updateAvailable": false, "status": "unknown", "error": "" },
            "geosite": { "installed": false, "updateAvailable": false, "status": "unknown", "error": "" },
        });
        if geo_source == "custom" {
            for (file, key) in [("geoip.dat", "geoip"), ("geosite.dat", "geosite")] {
                let exists = xray_dir.join(file).is_file();
                geodata[key]["installed"] = json!(exists);
                geodata[key]["status"] = json!(if exists { "custom" } else { "missing" });
                geodata[key]["updateAvailable"] = json!(!exists);
            }
        } else {
            let spec = geodata_preset_spec(&geo_source);
            let check_one = |repo: &str, asset_name: &str, file: &str, entry: &mut Value| {
                let path = xray_dir.join(file);
                let exists = path.is_file();
                entry["installed"] = json!(exists);
                if !exists {
                    entry["updateAvailable"] = json!(true);
                    entry["status"] = json!("missing");
                    return;
                }
                match Self::latest_release(&agent, repo) {
                    Ok((_tag, assets)) => {
                        let latest = assets
                            .iter()
                            .find(|(name, _)| name == asset_name)
                            .map(|(_, digest)| digest.clone());
                        match (
                            std::fs::read(&path).ok().map(|bytes| hex::encode(Sha256::digest(&bytes))),
                            latest,
                        ) {
                            (Some(local), Some(latest)) if !latest.is_empty() => {
                                let update = !local.eq_ignore_ascii_case(&latest);
                                entry["updateAvailable"] = json!(update);
                                entry["status"] =
                                    json!(if update { "update-available" } else { "up-to-date" });
                            }
                            (Some(_), Some(_)) => {
                                entry["status"] = json!("installed");
                            }
                            (_, None) => {
                                entry["status"] = json!("unknown");
                                entry["error"] = json!(format!("no {asset_name} asset in latest release"));
                            }
                            (None, _) => {
                                entry["status"] = json!("error");
                                entry["error"] = json!(format!("failed to read {file}"));
                            }
                        }
                    }
                    Err(error) => {
                        entry["status"] = json!("error");
                        entry["error"] = json!(error.to_string());
                    }
                }
            };
            check_one(spec.geoip_repo, spec.geoip_asset, "geoip.dat", &mut geodata["geoip"]);
            check_one(spec.geosite_repo, spec.geosite_asset, "geosite.dat", &mut geodata["geosite"]);
        }

        json!({
            "checkedAt": now(),
            "autoUpdate": self.auto_update_enabled(),
            "binary": binary,
            "geodata": geodata,
        })
    }

    /// Returns the update status, cached for five minutes unless `force`.
    pub fn check_updates(self: &Arc<Self>, force: bool) -> Value {
        if let Ok(cache) = self.update_cache.lock() {
            if let Some((ts, value)) = cache.as_ref() {
                if !force && now().saturating_sub(*ts) < 300 {
                    return value.clone();
                }
            }
        }
        let value = self.compute_updates();
        if let Ok(mut cache) = self.update_cache.lock() {
            *cache = Some((now(), value.clone()));
        }
        value
    }

    /// Automatically updates the xray-rust binary and geo databases when
    /// `xray/autoUpdate` is enabled. Runs at most once every six hours; the
    /// caller (the hourly intel worker) may call it on every tick.
    pub fn maybe_auto_update(self: &Arc<Self>) {
        if !self.is_enabled() || !self.auto_update_enabled() {
            return;
        }
        let stamp_path = self.data_dir.join("xray/.auto_update_checked_at");
        let last = std::fs::read_to_string(&stamp_path)
            .ok()
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(0);
        if now().saturating_sub(last) < 6 * 3600 {
            return;
        }
        let xray_dir = self.data_dir.join("xray");
        if let Err(err) = std::fs::create_dir_all(&xray_dir) {
            tracing::warn!(%err, path = %xray_dir.display(), "xray: failed to create xray dir for auto-update stamp");
        }
        if let Err(err) = std::fs::write(&stamp_path, now().to_string().as_bytes()) {
            tracing::warn!(%err, path = %stamp_path.display(), "xray: failed to write auto-update stamp");
        }

        let updates = self.check_updates(true);
        let binary_update = updates
            .pointer("/binary/updateAvailable")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if binary_update {
            match self.download_and_install_binary() {
                Ok(path) => {
                    tracing::info!(path = %path, "xray: auto-update installed a new binary");
                }
                Err(error) => tracing::warn!(%error, "xray: auto-update binary failed"),
            }
        }

        let geo_update = updates
            .pointer("/geodata/geoip/updateAvailable")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || updates
                .pointer("/geodata/geosite/updateAvailable")
                .and_then(Value::as_bool)
                .unwrap_or(false);
        if geo_update {
            // Skip when the scheduled 24h refresh already ran recently.
            let recent = std::fs::read_to_string(self.data_dir.join("xray/.geodata_updated_at"))
                .ok()
                .and_then(|s| s.trim().parse::<i64>().ok())
                .is_some_and(|ts| now().saturating_sub(ts) < 6 * 3600);
            if !recent {
                match self.download_and_install_geodata() {
                    Ok(_) => {
                        tracing::info!("xray: auto-update installed new geo databases");
                        if self.is_connected() {
                            if let Err(error) = self.connect_last() {
                                tracing::warn!(%error, "xray: failed to reload after geo auto-update");
                            }
                        }
                    }
                    Err(error) => tracing::warn!(%error, "xray: auto-update geodata failed"),
                }
            }
        }
    }

    /// Returns the process state enriched with live traffic counters. Stats
    /// are only queried for a running process; failures are logged and leave
    /// the `traffic` field unset so the status endpoint stays usable.
    pub fn status(&self) -> XrayStatus {
        let mut status = self.manager.status();
        if status.connected && self.stats.available() {
            match self.stats.traffic("proxy") {
                Ok(snapshot) => {
                    status.traffic = Some(TrafficStatus {
                        uplink: snapshot.uplink,
                        downlink: snapshot.downlink,
                    });
                }
                Err(error) => tracing::warn!(%error, "xray: stats unavailable"),
            }
        }
        status
    }

    /// Returns the PID of the active Xray child process, if running.
    pub fn active_pid(&self) -> Option<u32> {
        self.manager.active_pid()
    }

    /// Returns built-in routing presets for a node (`"ru-direct"`, `"bypass-ads"`, `"global-vpn"`).
    pub fn preset_rules(preset: &str) -> Vec<String> {
        match preset.trim().to_ascii_lowercase().as_str() {
            "ru-direct" | "ru_direct" => vec![
                "- geoip:ru".to_string(),
                "- geosite:category-ru".to_string(),
                "- geosite:category-ads-all".to_string(),
                "+ geosite:youtube".to_string(),
                "+ geosite:openai".to_string(),
                "+ geosite:discord".to_string(),
            ],
            "bypass-ads" | "ads" => vec!["- geosite:category-ads-all".to_string()],
            "global-vpn" | "global" => Vec::new(),
            _ => Vec::new(),
        }
    }

    /// Returns configured Xray-internal routing rules (`xray/rules`, e.g. `geosite:`/`geoip:`).
    /// Per-app and firewall endpoint rules (`spn/usagePolicy`) are enforced by the firewall directly.
    pub fn routing_rules(&self) -> Vec<String> {
        let mut rules = self.config.get_as_string_array("xray/rules", &[])();
        // Always ensure private LAN subnets and local addresses are bypassed directly.
        let has_lan_bypass = rules.iter().any(|r| {
            let trimmed = r.trim();
            trimmed.starts_with('-')
                && (trimmed.contains("LAN")
                    || trimmed.contains("geoip:private")
                    || trimmed.contains("192.168."))
        });
        if !has_lan_bypass {
            rules.insert(0, "- LAN".to_string());
            rules.insert(1, "- Localhost".to_string());
        }
        rules
    }

    /// Merges per-node routing rules + preset + global `xray/rules`, keeping `- LAN`/`- Localhost` first.
    pub fn routing_rules_for_node(&self, node: &XrayNode) -> Vec<String> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut push_unique = |rule: String| {
            let trimmed = rule.trim().to_string();
            if !trimmed.is_empty() && seen.insert(trimmed.clone()) {
                out.push(trimmed);
            }
        };
        if !node.ignore_lan {
            push_unique("- LAN".to_string());
        }
        push_unique("- Localhost".to_string());
        for rule in &node.routing_rules {
            push_unique(rule.clone());
        }
        for rule in Self::preset_rules(&node.rule_preset) {
            push_unique(rule);
        }
        if node.rule_preset.trim() != "global-vpn" {
            for rule in self.routing_rules() {
                if node.ignore_lan && rule.trim() == "- LAN" {
                    continue;
                }
                push_unique(rule);
            }
        }
        out
    }

    /// Returns editable structural metadata for a stored node (credentials remain masked).
    pub fn node_edit_info(&self, id: &str) -> Result<NodeEditInfo> {
        let node = self.store.get_node(id)?;
        let parsed = parser::parse_link(&node.raw_config)
            .map_err(|e| crate::Error::InvalidRequest(e.to_string()))?;
        let wg = parsed.wireguard.as_ref();
        Ok(NodeEditInfo {
            id: node.id,
            subscription_id: node.subscription_id,
            name: node.name,
            country: node.country_code,
            country_name: node.country_name,
            protocol: parsed.protocol.as_str().to_string(),
            address: parsed.address,
            port: parsed.port,
            method: parsed.method,
            network: parsed.network,
            security: parsed.security,
            path: parsed.path,
            host: parsed.host,
            sni: parsed.sni,
            fingerprint: parsed.fingerprint,
            alpn: parsed.alpn,
            encryption: parsed.encryption,
            flow: parsed.flow,
            service_name: parsed.service_name,
            header_type: parsed.header_type,
            xhttp_mode: parsed.xhttp_mode,
            xhttp_extra: parsed.xhttp_extra,
            grpc_multi_mode: parsed.grpc_multi_mode,
            grpc_authority: parsed.grpc_authority,
            kcp_seed: parsed.kcp_seed,
            ws_heartbeat_period: parsed.ws_heartbeat_period,
            pinned_peer_cert: parsed.pinned_peer_cert,
            verify_peer_cert_by_name: parsed.verify_peer_cert_by_name,
            ech_config_list: parsed.ech_config_list,
            mux_enabled: parsed.mux_enabled,
            mux_concurrency: parsed.mux_concurrency,
            fragment_enabled: parsed.fragment_enabled,
            tcp_fast_open: parsed.tcp_fast_open,
            tcp_keep_alive_interval: parsed.tcp_keep_alive_interval,
            headers: parsed.headers.into_iter().collect(),
            plugin: parsed.plugin,
            plugin_opts: parsed.plugin_opts,
            hy_obfs: parsed.hy_obfs,
            hy_obfs_password: parsed.hy_obfs_password,
            hy_pin: parsed.hy_pin,
            hy_mport: parsed.hy_mport,
            wg_public_key: wg.map(|w| w.public_key.clone()).unwrap_or_default(),
            wg_pre_shared_key: wg.map(|w| w.pre_shared_key.clone()).unwrap_or_default(),
            wg_addresses: wg.map(|w| w.addresses.clone()).unwrap_or_default(),
            wg_dns: wg.map(|w| w.dns.clone()).unwrap_or_default(),
            wg_mtu: wg.map(|w| w.mtu).unwrap_or(0),
            wg_keep_alive: wg.map(|w| w.keep_alive).unwrap_or(0),
            wg_jc: wg.map(|w| w.jc).unwrap_or(0),
            wg_jmin: wg.map(|w| w.jmin).unwrap_or(0),
            wg_jmax: wg.map(|w| w.jmax).unwrap_or(0),
            wg_s1: wg.map(|w| w.s1).unwrap_or(0),
            wg_s2: wg.map(|w| w.s2).unwrap_or(0),
            wg_s3: wg.map(|w| w.s3).unwrap_or(0),
            wg_s4: wg.map(|w| w.s4).unwrap_or(0),
            wg_h1: wg.map(|w| w.h1.clone()).unwrap_or_default(),
            wg_h2: wg.map(|w| w.h2.clone()).unwrap_or_default(),
            wg_h3: wg.map(|w| w.h3.clone()).unwrap_or_default(),
            wg_h4: wg.map(|w| w.h4.clone()).unwrap_or_default(),
            wg_i1: wg.map(|w| w.i1.clone()).unwrap_or_default(),
            wg_i2: wg.map(|w| w.i2.clone()).unwrap_or_default(),
            wg_i3: wg.map(|w| w.i3.clone()).unwrap_or_default(),
            wg_i4: wg.map(|w| w.i4.clone()).unwrap_or_default(),
            wg_i5: wg.map(|w| w.i5.clone()).unwrap_or_default(),
            reality_public_key: parsed.reality_public_key,
            reality_short_id: parsed.reality_short_id,
            reality_spider_x: parsed.reality_spider_x,
            routing_rules: node.routing_rules,
            rule_preset: node.rule_preset,
            ignore_lan: node.ignore_lan,
            has_credential: !parsed.credential.is_empty() || !parsed.password.is_empty(),
        })
    }

    /// Updates editable fields, share link, or per-node routing rules for a stored node.
    /// Re-encodes `raw_config`, preserves existing secrets when omitted, and reconnects if active.
    pub fn update_node(self: &Arc<Self>, id: &str, req: UpdateNodeRequest) -> Result<XrayNode> {
        let existing = self.store.get_node(id)?;
        let mut parsed = if let Some(link) = req.share_link.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            parser::parse_link(link).map_err(|e| crate::Error::InvalidRequest(e.to_string()))?
        } else {
            parser::parse_link(&existing.raw_config)
                .map_err(|e| crate::Error::InvalidRequest(e.to_string()))?
        };

        if let Some(name) = req.name {
            parsed.name = name.trim().to_string();
        }
        if let Some(proto) = req.protocol {
            let p = Protocol::parse(&proto);
            if p != Protocol::Unknown {
                parsed.protocol = p;
            }
        }
        if let Some(addr) = req.address {
            let trimmed = addr.trim().to_string();
            if trimmed.is_empty() {
                return Err(crate::Error::InvalidRequest("address must not be empty".into()));
            }
            parsed.address = trimmed;
        }
        if let Some(port) = req.port {
            if port == 0 {
                return Err(crate::Error::InvalidRequest("port must be between 1 and 65535".into()));
            }
            parsed.port = port;
        }
        let cred_override = req.credential.filter(|s| !s.trim().is_empty()).map(|s| s.trim().to_string());
        if let Some(ref cred) = cred_override {
            parsed.credential = cred.clone();
            if parsed.protocol == crate::model::Protocol::AnyTls {
                parsed.password = cred.clone();
            }
        }
        if let Some(pass) = req.password.filter(|s| !s.trim().is_empty()) {
            parsed.password = pass.trim().to_string();
        }
        if let Some(method) = req.method {
            parsed.method = method.trim().to_string();
        }
        if let Some(net) = req.network {
            parsed.network = net.trim().to_string();
        }
        if let Some(sec) = req.security {
            parsed.security = sec.trim().to_string();
        }
        if let Some(path) = req.path {
            parsed.path = path.trim().to_string();
        }
        if let Some(host) = req.host {
            parsed.host = host.trim().to_string();
        }
        if let Some(sni) = req.sni {
            parsed.sni = sni.trim().to_string();
        }
        if let Some(fp) = req.fingerprint {
            parsed.fingerprint = fp.trim().to_string();
        }
        if let Some(alpn) = req.alpn {
            parsed.alpn = alpn.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        }
        if let Some(enc) = req.encryption {
            parsed.encryption = enc.trim().to_string();
        }
        if let Some(flow) = req.flow {
            parsed.flow = flow.trim().to_string();
        }
        if let Some(svc) = req.service_name {
            parsed.service_name = svc.trim().to_string();
        }
        if let Some(ht) = req.header_type {
            parsed.header_type = ht.trim().to_string();
        }
        if let Some(xm) = req.xhttp_mode {
            parsed.xhttp_mode = xm.trim().to_string();
        }
        if let Some(xe) = req.xhttp_extra {
            parsed.xhttp_extra = xe.trim().to_string();
        }
        if let Some(mm) = req.grpc_multi_mode {
            parsed.grpc_multi_mode = mm;
        }
        if let Some(ga) = req.grpc_authority {
            parsed.grpc_authority = ga.trim().to_string();
        }
        if let Some(seed) = req.kcp_seed {
            parsed.kcp_seed = seed.trim().to_string();
        }
        if let Some(hb) = req.ws_heartbeat_period {
            parsed.ws_heartbeat_period = hb;
        }
        if let Some(pcs) = req.pinned_peer_cert {
            parsed.pinned_peer_cert = pcs.trim().to_string();
        }
        if let Some(vcn) = req.verify_peer_cert_by_name {
            parsed.verify_peer_cert_by_name = vcn.trim().to_string();
        }
        if let Some(ech) = req.ech_config_list {
            parsed.ech_config_list = ech.trim().to_string();
        }
        if let Some(mux) = req.mux_enabled {
            parsed.mux_enabled = mux;
        }
        if let Some(mc) = req.mux_concurrency {
            parsed.mux_concurrency = mc;
        }
        if let Some(frag) = req.fragment_enabled {
            parsed.fragment_enabled = frag;
        }
        if let Some(tfo) = req.tcp_fast_open {
            parsed.tcp_fast_open = tfo;
        }
        if let Some(ka) = req.tcp_keep_alive_interval {
            parsed.tcp_keep_alive_interval = ka;
        }
        if let Some(headers) = req.headers {
            parsed.headers = headers.into_iter().collect();
        }
        if let Some(plugin) = req.plugin {
            parsed.plugin = plugin.trim().to_string();
        }
        if let Some(opts) = req.plugin_opts {
            parsed.plugin_opts = opts.trim().to_string();
        }
        if let Some(obfs) = req.hy_obfs {
            parsed.hy_obfs = obfs.trim().to_string();
        }
        if let Some(obfs_pw) = req.hy_obfs_password {
            parsed.hy_obfs_password = obfs_pw.trim().to_string();
        }
        if let Some(pin) = req.hy_pin {
            parsed.hy_pin = pin.trim().to_string();
        }
        if let Some(mport) = req.hy_mport {
            parsed.hy_mport = mport.trim().to_string();
        }
        if parsed.protocol == Protocol::Wireguard {
            let wg = parsed.wireguard.get_or_insert_with(parser::WireGuardProfile::default);
            wg.endpoint = if parsed.address.contains(':') && !parsed.address.starts_with('[') {
                format!("[{}]:{}", parsed.address, parsed.port)
            } else {
                format!("{}:{}", parsed.address, parsed.port)
            };
            if let Some(cred) = cred_override {
                wg.secret_key = cred;
            }
            if let Some(pk) = req.wg_public_key {
                wg.public_key = pk.trim().to_string();
            }
            if let Some(psk) = req.wg_pre_shared_key {
                wg.pre_shared_key = psk.trim().to_string();
            }
            if let Some(addrs) = req.wg_addresses {
                wg.addresses = addrs.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            }
            if let Some(dns) = req.wg_dns {
                wg.dns = dns.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            }
            if let Some(mtu) = req.wg_mtu {
                wg.mtu = mtu;
            }
            if let Some(ka) = req.wg_keep_alive {
                wg.keep_alive = ka;
            }
            if let Some(v) = req.wg_jc { wg.jc = v; }
            if let Some(v) = req.wg_jmin { wg.jmin = v; }
            if let Some(v) = req.wg_jmax { wg.jmax = v; }
            if let Some(v) = req.wg_s1 { wg.s1 = v; }
            if let Some(v) = req.wg_s2 { wg.s2 = v; }
            if let Some(v) = req.wg_s3 { wg.s3 = v; }
            if let Some(v) = req.wg_s4 { wg.s4 = v; }
            if let Some(v) = req.wg_h1 { wg.h1 = v.trim().to_string(); }
            if let Some(v) = req.wg_h2 { wg.h2 = v.trim().to_string(); }
            if let Some(v) = req.wg_h3 { wg.h3 = v.trim().to_string(); }
            if let Some(v) = req.wg_h4 { wg.h4 = v.trim().to_string(); }
            if let Some(v) = req.wg_i1 { wg.i1 = v.trim().to_string(); }
            if let Some(v) = req.wg_i2 { wg.i2 = v.trim().to_string(); }
            if let Some(v) = req.wg_i3 { wg.i3 = v.trim().to_string(); }
            if let Some(v) = req.wg_i4 { wg.i4 = v.trim().to_string(); }
            if let Some(v) = req.wg_i5 { wg.i5 = v.trim().to_string(); }
            if wg.allowed_ips.is_empty() {
                wg.allowed_ips = vec!["0.0.0.0/0".into(), "::/0".into()];
            }
        }
        if let Some(pbk) = req.reality_public_key {
            parsed.reality_public_key = pbk.trim().to_string();
        }
        if let Some(sid) = req.reality_short_id {
            parsed.reality_short_id = sid.trim().to_string();
        }
        if let Some(spx) = req.reality_spider_x {
            parsed.reality_spider_x = spx.trim().to_string();
        }

        let new_link = parser::encode_share_link(&parsed);
        let mut updated = parser::parse_profile(&new_link, &existing.subscription_id, Some(&self.geoip))
            .map_err(|e| crate::Error::InvalidRequest(e.to_string()))?;
        updated.id = existing.id.clone();
        updated.routing_rules = req.routing_rules.unwrap_or(existing.routing_rules);
        updated.rule_preset = req.rule_preset.unwrap_or(existing.rule_preset);
        updated.ignore_lan = req.ignore_lan.unwrap_or(existing.ignore_lan);

        self.store.save_node(&updated)?;
        let is_active = self.store.active_node_id().as_deref() == Some(id);
        let is_extra = self
            .extra_node_ids
            .read()
            .map(|ids| ids.iter().any(|x| x == id))
            .unwrap_or(false);
        if (is_active || is_extra) && self.is_connected() {
            if let Some(active_id) = self.store.active_node_id() {
                if let Err(error) = self.connect_node(&active_id, None) {
                    tracing::warn!(%error, node_id = %active_id, "xray: failed to reconnect active node after node update");
                }
            }
        }
        Ok(updated)
    }

    /// Removes a single node by ID, disconnecting or reloading active nodes when needed.
    pub fn delete_node(self: &Arc<Self>, id: &str) -> Result<()> {
        let is_active = self.store.active_node_id().as_deref() == Some(id);
        let is_extra = self
            .extra_node_ids
            .read()
            .map(|ids| ids.iter().any(|x| x == id))
            .unwrap_or(false);
        if is_active && self.is_connected() {
            let _ = self.disconnect();
        }
        let res = self.store.remove_node(id);
        if res.is_ok() && !is_active && is_extra && self.is_connected() {
            if let Some(active_id) = self.store.active_node_id() {
                if let Err(error) = self.connect_node(&active_id, None) {
                    tracing::warn!(%error, node_id = %active_id, "xray: failed to reconnect active node after extra node deletion");
                }
            }
        }
        res
    }

    /// Removes a subscription and its nodes, disconnecting or reloading Xray if
    /// the active node or any active per-app extra node belonged to it.
    pub fn remove_subscription(self: &Arc<Self>, id: &str) -> Result<()> {
        let active_sub_id = self.store.active_subscription_id();
        let removed_extra = {
            let extra_ids = self
                .extra_node_ids
                .read()
                .map(|ids| ids.clone())
                .unwrap_or_default();
            if extra_ids.is_empty() {
                false
            } else {
                self.store
                    .list_nodes_for_subscription(id)
                    .unwrap_or_default()
                    .iter()
                    .any(|n| extra_ids.iter().any(|eid| eid == &n.id))
            }
        };
        self.store.remove(id)?;
        let remaining_count = self.store.list().map(|list| list.len()).unwrap_or(0);
        if active_sub_id.as_deref() == Some(id) || remaining_count == 0 {
            let _ = self.disconnect();
        } else if removed_extra && self.is_connected() {
            if let Some(active_id) = self.store.active_node_id() {
                if let Err(error) = self.connect_node(&active_id, None) {
                    tracing::warn!(%error, node_id = %active_id, "xray: failed to reload active node after subscription removal");
                }
            }
        }
        Ok(())
    }

    /// Returns GeoIP country codes and GeoSite category hints from downloaded `.dat` files
    /// (with curated fallback suggestions when geodata has not yet been downloaded).
    pub fn geodata_hints(&self) -> Value {
        let xray_dir = self.data_dir.join("xray");
        let geoip_path = xray_dir.join("geoip.dat");
        let geosite_path = xray_dir.join("geosite.dat");
        let geoip_avail = geoip_path.is_file();
        let geosite_avail = geosite_path.is_file();

        let mut geoip_codes = if geoip_avail {
            extract_dat_categories(&geoip_path, 250)
        } else {
            Vec::new()
        };
        let mut geosite_cats = if geosite_avail {
            extract_dat_categories(&geosite_path, 400)
        } else {
            Vec::new()
        };

        for fallback in ["ru", "us", "de", "nl", "fi", "gb", "fr", "jp", "sg", "tr", "private"] {
            if !geoip_codes.iter().any(|c| c.eq_ignore_ascii_case(fallback)) {
                geoip_codes.push(fallback.to_string());
            }
        }
        for fallback in [
            "category-ads-all",
            "category-ru",
            "youtube",
            "openai",
            "google",
            "discord",
            "telegram",
            "github",
            "steam",
            "twitch",
            "instagram",
            "netflix",
        ] {
            if !geosite_cats.iter().any(|c| c.eq_ignore_ascii_case(fallback)) {
                geosite_cats.push(fallback.to_string());
            }
        }

        json!({
            "geoipAvailable": geoip_avail,
            "geositeAvailable": geosite_avail,
            "geoipCodes": geoip_codes,
            "geositeCategories": geosite_cats,
            "presets": [
                { "id": "default", "name": "По умолчанию (глобальные правила)" },
                { "id": "ru-direct", "name": "РФ напрямую + YouTube/AI/Discord в VPN" },
                { "id": "bypass-ads", "name": "Блокировка рекламы (category-ads-all)" },
                { "id": "global-vpn", "name": "Весь интернет-трафик через VPN" }
            ]
        })
    }

    /// Refreshes subscriptions and returns the number of discovered nodes.
    /// Fetch errors are logged and reported as zero; they never abort startup.
    pub fn refresh(&self, id: &str, fetcher: Option<&dyn SubscriptionFetcher>) -> usize {
        let fallback = HttpFetcher::new();
        let fetcher = fetcher.unwrap_or(&fallback);
        match self.store.refresh(id, fetcher, Some(&self.geoip)) {
            Ok(count) => {
                // replace_nodes clears the active pointer when the selected
                // node disappeared. Stop the old process too instead of
                // keeping a stale connection with no selectable node.
                if self.is_connected() && self.store.active_node_id().is_none() {
                    tracing::warn!("xray: active node disappeared during subscription refresh");
                    if let Err(error) = self.manager.disconnect() {
                        tracing::warn!(%error, "xray: failed to disconnect after active node disappeared");
                    }
                    self.reset_vpn_config();
                }
                count
            }
            Err(error) => {
                tracing::warn!(%error, "xray: subscription refresh failed");
                0
            }
        }
    }

    /// Re-resolves country codes and map coordinates for all stored nodes.
    pub fn refresh_node_locations(&self) -> Result<usize> {
        self.store.refresh_all_locations(&self.geoip)
    }

    /// Returns true if Xray is currently running/connected.
    pub fn is_connected(&self) -> bool {
        self.manager.status().connected
    }

    /// Returns the running child's inbound port/protocol.
    pub fn active_inbound(&self) -> Option<(u16, InboundProtocol)> {
        self.manager.active_inbound()
    }

    fn stale_xray_proxy_url(&self, port: u16) -> String {
        let scheme = if matches!(self.configured_inbound(), InboundProtocol::Http) {
            "http"
        } else {
            "socks5"
        };
        format!("{scheme}://127.0.0.1:{port}")
    }

    fn clear_stale_splittun_proxy(&self, port: u16) {
        let xray_proxy = self.stale_xray_proxy_url(port);
        if self.config.get_as_string("splittun/proxy", "")() == xray_proxy {
            if let Err(error) = self.config.set_config_option(
                "splittun/proxy",
                serde_json::Value::String(String::new()),
            ) {
                tracing::warn!(%error, "xray: failed to clear stale splittun/proxy");
            }
        }
    }

    /// Clears VPN state only. Split Tunnel settings are intentionally left
    /// untouched, so disconnecting Xray does not disable Split Tunnel.
    pub(crate) fn reset_vpn_config(&self) {
        if let Err(error) = self.config.set_config_option("spn/enable", serde_json::Value::Bool(false)) {
            tracing::warn!(%error, "xray: failed to clear spn/enable in reset_vpn_config");
        }
        let port = self.configured_inbound_port();
        self.clear_stale_splittun_proxy(port);
    }

    /// Returns whether the Xray integration is enabled in the current config.
    pub fn is_enabled(&self) -> bool {
        self.config.get_as_bool(CFG_XRAY_ENABLE, true)()
    }

    /// Returns the configured local inbound port, clamped to a valid u16.
    pub fn configured_inbound_port(&self) -> u16 {
        self.config
            .get_as_int(CFG_XRAY_INBOUND_PORT, i64::from(DEFAULT_INBOUND_PORT))()
            .clamp(1, u16::MAX as i64) as u16
    }

    /// Returns the configured local inbound protocol.
    pub fn configured_inbound(&self) -> InboundProtocol {
        if self
            .config
            .get_as_string(CFG_XRAY_INBOUND_PROTOCOL, "socks")()
            .eq_ignore_ascii_case("http")
        {
            InboundProtocol::Http
        } else {
            InboundProtocol::Socks
        }
    }

    fn resolve_extra_nodes(&self, primary_id: &str) -> Vec<XrayNode> {
        let ids = self
            .extra_node_ids
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_default();
        ids.into_iter()
            .filter(|id| id != primary_id)
            .filter_map(|id| self.store.get_node(&id).ok())
            .collect()
    }

    /// Updates the set of extra per-app VPN node IDs and hot-reloads Xray if connected.
    pub fn set_app_node_ids(self: &Arc<Self>, ids: Vec<String>) -> Result<()> {
        let mut normalized: Vec<String> = ids
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        normalized.sort();
        normalized.dedup();
        let changed = {
            let mut guard = self
                .extra_node_ids
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if *guard == normalized {
                false
            } else {
                *guard = normalized;
                true
            }
        };
        if changed && self.is_connected() {
            if let Some(active_id) = self.store.active_node_id() {
                self.connect_node(&active_id, None)?;
            }
        }
        Ok(())
    }

    /// Connects to a specific node ID using stored routing rules and optional inbound port.
    pub fn connect_node(
        self: &Arc<Self>,
        node_id: &str,
        inbound_port_override: Option<u16>,
    ) -> Result<XrayStatus> {
        self.connect_node_inner(node_id, inbound_port_override, true)
    }

    fn connect_node_inner(
        self: &Arc<Self>,
        node_id: &str,
        inbound_port_override: Option<u16>,
        reset_on_error: bool,
    ) -> Result<XrayStatus> {
        let _connect_guard = self
            .connect_op_lock
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if !self.is_enabled() {
            if reset_on_error {
                self.reset_vpn_config();
            }
            return Err(crate::Error::Disabled);
        }
        if !self.manager.binary_available() {
            if reset_on_error {
                self.reset_vpn_config();
            }
            return Err(crate::Error::Process(format!("binary not found: {XRAY_BINARY_NAME}")));
        }

        let node = match self.store.get_node(node_id) {
            Ok(node) => node,
            Err(error) => {
                // If connecting the stored last node failed because it was removed,
                // clear stale state so spn/enable does not stay true.
                if self.store.last_node_id().as_deref() == Some(node_id) {
                    self.store.clear_last_node();
                }
                self.store.clear_active();
                if reset_on_error {
                    self.reset_vpn_config();
                }
                return Err(error);
            }
        };

        let inbound_port = inbound_port_override.unwrap_or_else(|| self.configured_inbound_port());
        tracing::info!(node = %node.name, "xray: connecting to node");
        let rules = self.routing_rules_for_node(&node);
        let custom_rules = if rules.is_empty() { None } else { Some(rules.as_slice()) };
        let extra_nodes = self.resolve_extra_nodes(&node.id);
        if let Err(error) = self.manager.connect_with_rules_and_extras(
            &node,
            inbound_port,
            self.configured_inbound(),
            custom_rules,
            &extra_nodes,
        ) {
            self.store.clear_active();
            if reset_on_error {
                self.reset_vpn_config();
            }
            return Err(error);
        }

        self.store.set_active(&node.subscription_id, &node.id)?;
        if inbound_port_override.is_some() {
            if let Err(error) = self.config.set_config_option(
                CFG_XRAY_INBOUND_PORT,
                serde_json::Value::Number(u64::from(inbound_port).into()),
            ) {
                tracing::warn!(%error, inbound_port, "xray: failed to persist inbound port override");
            }
        }
        if let Err(error) = self.config.set_config_option("spn/enable", serde_json::Value::Bool(true)) {
            tracing::warn!(%error, "xray: failed to persist spn/enable=true");
        }
        self.clear_stale_splittun_proxy(inbound_port);

        let probe = Arc::clone(self);
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            probe.manager.probe_exit_ip(Some(&probe.geoip));
        });
        Ok(self.manager.status())
    }

    /// Connects to the last selected/active node using stored routing rules and inbound settings.
    pub fn connect_last(self: &Arc<Self>) -> Result<XrayStatus> {
        if !self.is_enabled() {
            self.reset_vpn_config();
            return Err(crate::Error::Disabled);
        }
        let node_id = self
            .store
            .last_node_id()
            .ok_or_else(|| {
                self.reset_vpn_config();
                crate::Error::Process("no previous active node found to connect".into())
            })?;
        self.connect_node_inner(&node_id, None, true)
    }

    /// Reconnects to the last active node during health recovery without clearing `spn/enable`
    /// on transient failures so the core retry counter can reach its threshold.
    pub fn connect_last_for_recovery(self: &Arc<Self>) -> Result<XrayStatus> {
        if !self.is_enabled() {
            return Err(crate::Error::Disabled);
        }
        let node_id = self
            .store
            .last_node_id()
            .ok_or_else(|| crate::Error::Process("no previous active node found to connect".into()))?;
        self.connect_node_inner(&node_id, None, false)
    }

    /// Disconnects Xray and resets proxy/spn config while preserving last_node_id in database.
    pub fn disconnect(&self) -> XrayStatus {
        let _connect_guard = self
            .connect_op_lock
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Err(error) = self.manager.disconnect() {
            tracing::warn!(%error, "xray: manager disconnect failed");
        }
        self.store.clear_active();
        self.reset_vpn_config();
        self.manager.status()
    }

    /// Toggles Xray on or off. If connected, disconnects; if disconnected, connects to last node.
    pub fn toggle(self: &Arc<Self>) -> Result<XrayStatus> {
        if self.is_connected() {
            Ok(self.disconnect())
        } else {
            self.connect_last()
        }
    }

    /// Starts the service: restores the last selected node when one exists and auto-connect is enabled.
    pub fn start(self: &Arc<Self>) {
        if !self.is_enabled() {
            tracing::info!("xray: integration is disabled in settings");
            self.reset_vpn_config();
            return;
        }
        if !self.manager.binary_available() {
            tracing::warn!(
                binary = XRAY_BINARY_NAME,
                "xray: binary not found; integration stays inactive"
            );
            self.reset_vpn_config();
            return;
        }
        let auto_connect = self.config.get_as_bool(CFG_XRAY_AUTO_CONNECT, false)();
        if !auto_connect {
            tracing::info!("xray: auto-connect is disabled in settings");
            self.reset_vpn_config();
            return;
        }
        if let Err(error) = self.connect_last() {
            tracing::info!(%error, "xray: auto-connect skipped or no previous active node");
        }
    }

    /// Stops the child process; called when the core shuts down.
    pub fn stop(&self) {
        self.manager.stop();
        self.reset_vpn_config();
    }
}

fn read_varint(buf: &[u8], pos: &mut usize) -> Option<usize> {
    let mut val = 0usize;
    let mut shift = 0u32;
    while *pos < buf.len() {
        let b = buf[*pos];
        *pos += 1;
        val |= ((b & 0x7f) as usize) << shift;
        if (b & 0x80) == 0 {
            return Some(val);
        }
        shift += 7;
        if shift > 28 {
            return None;
        }
    }
    None
}

/// Scans an Xray protobuf `.dat` list (`GeoIPList` / `GeoSiteList`) and extracts
/// field #1 category/country codes without loading full IP/domain tries.
fn extract_dat_categories(path: &Path, limit: usize) -> Vec<String> {
    let Ok(data) = std::fs::read(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut pos = 0usize;
    while pos < data.len() && out.len() < limit {
        let Some(tag) = read_varint(&data, &mut pos) else {
            break;
        };
        let wire = tag & 0x7;
        let field = tag >> 3;
        match wire {
            0 => {
                if read_varint(&data, &mut pos).is_none() {
                    break;
                }
            }
            1 => {
                if pos.checked_add(8).is_some_and(|e| e <= data.len()) {
                    pos += 8;
                } else {
                    break;
                }
            }
            2 => {
                let Some(len) = read_varint(&data, &mut pos) else {
                    break;
                };
                let Some(end) = pos.checked_add(len).filter(|e| *e <= data.len()) else {
                    break;
                };
                if field == 1 {
                    let msg = &data[pos..end];
                    let mut mp = 0usize;
                    if let Some(mtag) = read_varint(msg, &mut mp) {
                        if mtag == 0x0a {
                            if let Some(slen) = read_varint(msg, &mut mp) {
                                if let Some(send) = mp.checked_add(slen).filter(|e| *e <= msg.len()) {
                                    if let Ok(code) = std::str::from_utf8(&msg[mp..send]) {
                                        let lower = code.trim().to_ascii_lowercase();
                                        if !lower.is_empty()
                                            && lower.len() <= 64
                                            && lower.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                                            && seen.insert(lower.clone())
                                        {
                                            out.push(lower);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                pos = end;
            }
            5 => {
                if pos.checked_add(4).is_some_and(|e| e <= data.len()) {
                    pos += 4;
                } else {
                    break;
                }
            }
            _ => break,
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_explicit_and_missing_binary() {
        let temp = std::env::temp_dir().join(format!("xray-explicit-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let safe_dir = temp.join("bin");
        std::fs::create_dir_all(&safe_dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&safe_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert!(xray_binary_path("/non/existent/path/xray", &temp, &safe_dir).is_none());

        let target_name = if cfg!(windows) { "xray-rust.exe" } else { "xray-rust" };
        let valid_bin = safe_dir.join(target_name);
        std::fs::write(&valid_bin, b"").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&valid_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path_str = valid_bin.to_string_lossy().into_owned();
        let resolved = xray_binary_path(&path_str, &temp, &safe_dir).unwrap();
        assert_eq!(
            Path::new(&resolved),
            std::fs::canonicalize(&valid_bin).unwrap().as_path()
        );

        // Arbitrary binary names must be rejected even if they exist.
        let evil_bin = safe_dir.join(if cfg!(windows) { "evil.exe" } else { "sh" });
        std::fs::write(&evil_bin, b"").unwrap();
        assert!(xray_binary_path(&evil_bin.to_string_lossy(), &temp, &safe_dir).is_none());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // World-writable binary must be rejected.
            std::fs::set_permissions(&valid_bin, std::fs::Permissions::from_mode(0o777)).unwrap();
            assert!(xray_binary_path(&path_str, &temp, &safe_dir).is_none());
        }

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn resolves_binary_in_data_or_bin_dir() {
        let temp = std::env::temp_dir().join(format!("xray-find-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let bin_dir = temp.join("bin");
        let data_dir = temp.join("data");
        let xray_data = data_dir.join("xray");
        std::fs::create_dir_all(&bin_dir).unwrap();
        std::fs::create_dir_all(&xray_data).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&bin_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        let target_name = if cfg!(windows) { "xray-rust.exe" } else { "xray-rust" };
        // Binary placed in mutable data_dir/xray must NEVER be selected.
        std::fs::write(xray_data.join(target_name), b"").unwrap();
        let data_canon = std::fs::canonicalize(&data_dir).unwrap();
        if let Some(found) = xray_binary_path("", &data_dir, &bin_dir) {
            assert!(
                !Path::new(&found).starts_with(&data_canon),
                "unexpectedly resolved binary from mutable data_dir: {found}"
            );
        }

        // Binary placed in trusted bin_dir resolves cleanly.
        let trusted = bin_dir.join(target_name);
        std::fs::write(&trusted, b"").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&trusted, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let found = xray_binary_path("", &data_dir, &bin_dir).unwrap();
        assert!(Path::new(&found).starts_with(std::fs::canonicalize(&bin_dir).unwrap()));
        assert!(found.ends_with(target_name));

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn validates_github_repo_slugs() {
        assert!(is_valid_github_repo("VLOD-ZDOV/xray-rs"));
        assert!(is_valid_github_repo("XTLS/Xray-core"));
        assert!(is_valid_github_repo("owner.1/repo_2-test"));
        assert!(!is_valid_github_repo(""));
        assert!(!is_valid_github_repo("only-owner"));
        assert!(!is_valid_github_repo("a/b/c"));
        assert!(!is_valid_github_repo("../evil"));
        assert!(!is_valid_github_repo("owner/.."));
        assert!(!is_valid_github_repo("owner/repo?foo=bar"));
        assert!(!is_valid_github_repo("owner/repo#frag"));
    }

    #[test]
    fn selects_raw_asset_over_zip_and_falls_back_to_zip() {
        let both = vec![
            ("Xray-linux-64.zip".to_string(), "ziphash".to_string()),
            ("xray-linux-amd64".to_string(), "rawhash".to_string()),
        ];
        assert_eq!(
            select_xray_asset_for(&both, Some("xray-linux-amd64"), Some("Xray-linux-64.zip")),
            Some(("xray-linux-amd64".to_string(), "rawhash".to_string(), false))
        );

        let zip_only = vec![("Xray-linux-64.zip".to_string(), "ziphash".to_string())];
        assert_eq!(
            select_xray_asset_for(&zip_only, Some("xray-linux-amd64"), Some("Xray-linux-64.zip")),
            Some(("Xray-linux-64.zip".to_string(), "ziphash".to_string(), true))
        );

        let missing = vec![("xray-macos-arm64".to_string(), "other".to_string())];
        assert_eq!(
            select_xray_asset_for(&missing, Some("xray-linux-amd64"), Some("Xray-linux-64.zip")),
            None
        );
    }

    #[test]
    fn geodata_presets_and_custom_url_validation() {
        assert_eq!(geodata_preset_spec("loyalsoldier").geoip_repo, "Loyalsoldier/v2ray-rules-dat");
        assert_eq!(geodata_preset_spec("runetfreedom").geoip_repo, "runetfreedom/russia-v2ray-rules-dat");
        assert_eq!(geodata_preset_spec("v2fly").geosite_asset, "dlc.dat");
        assert_eq!(geodata_preset_spec("metacubex").geoip_repo, "MetaCubeX/meta-rules-dat");

        assert!(validate_geodata_url("https://github.com/Loyalsoldier/v2ray-rules-dat/releases/latest/download/geoip.dat").is_ok());
        assert!(validate_geodata_url("http://example.com/geoip.dat").is_err());
        assert!(validate_geodata_url("file:///etc/passwd").is_err());
        assert!(validate_geodata_url("https://127.0.0.1/geoip.dat").is_err());
        assert!(validate_geodata_url("https://localhost/geoip.dat").is_err());
        assert!(validate_geodata_url("").is_err());
    }

    #[test]
    fn resolves_bare_binary_in_bin_dir_and_recovers_stale_config() {
        let temp = std::env::temp_dir().join(format!("xray-bare-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let bin_dir = temp.join("bin");
        let data_dir = temp.join("data");
        std::fs::create_dir_all(&bin_dir).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&bin_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let target_name = if cfg!(windows) { "xray-rust.exe" } else { "xray-rust" };
        let trusted = bin_dir.join(target_name);
        std::fs::write(&trusted, b"dummy").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&trusted, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        // Bare "xray-rust" / "xray-rust.exe" must resolve to bin_dir even when not in PATH.
        let bare = xray_binary_path(target_name, &data_dir, &bin_dir).unwrap();
        assert_eq!(Path::new(&bare), std::fs::canonicalize(&trusted).unwrap().as_path());

        // Stale configured path falls back to auto-detect in Xray::new_with_pid_and_ports and persists "".
        let config = Arc::new(Config::new());
        register_options(&config).unwrap();
        let dbs = Arc::new(Databases::new(&data_dir).unwrap());
        config.register_database(&dbs).unwrap();
        let cfg_file = data_dir.join("config.json");
        std::fs::write(
            &cfg_file,
            serde_json::to_vec(&json!({ "xray": { "binary": "/nonexistent/old/xray-rust" } })).unwrap(),
        )
        .unwrap();
        config.start(&cfg_file).unwrap();
        let geoip = Arc::new(GeoIp::new());
        let xray = Xray::new(&config, &dbs, geoip, data_dir.clone(), bin_dir.clone());
        assert!(xray.manager.binary_available());
        assert_eq!(
            Path::new(&xray.manager.binary()),
            std::fs::canonicalize(&trusted).unwrap().as_path()
        );
        assert_eq!(config.get_as_string(CFG_XRAY_BINARY_NAMESPACED, "unset")(), "");

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn remove_subscription_clears_active_state_and_tracks_extra_nodes() {
        let temp = std::env::temp_dir().join(format!("xray-remove-sub-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let bin_dir = temp.join("bin");
        let data_dir = temp.join("data");
        std::fs::create_dir_all(&bin_dir).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();

        let config = Arc::new(Config::new());
        register_options(&config).unwrap();
        let dbs = Arc::new(Databases::new(&data_dir).unwrap());
        config.register_database(&dbs).unwrap();
        let cfg_file = data_dir.join("config.json");
        std::fs::write(&cfg_file, "{}").unwrap();
        config.start(&cfg_file).unwrap();
        let geoip = Arc::new(GeoIp::new());
        let xray = Xray::new(&config, &dbs, geoip, data_dir, bin_dir);

        let sub1 = xray
            .store
            .add(&AddSubscriptionRequest {
                name: "Sub 1".into(),
                url: "vless://00010203-0405-0607-0809-0a0b0c0d0e0f@one.example.com:443#Node1".into(),
                enabled: true,
                ..AddSubscriptionRequest::default()
            })
            .unwrap();
        let sub2 = xray
            .store
            .add(&AddSubscriptionRequest {
                name: "Sub 2".into(),
                url: "vless://10010203-0405-0607-0809-0a0b0c0d0e0f@two.example.com:443#Node2".into(),
                enabled: true,
                ..AddSubscriptionRequest::default()
            })
            .unwrap();
        xray.refresh(&sub1.id, None);
        xray.refresh(&sub2.id, None);
        let nodes1 = xray.store.list_nodes_for_subscription(&sub1.id).unwrap();
        let nodes2 = xray.store.list_nodes_for_subscription(&sub2.id).unwrap();
        assert_eq!(nodes1.len(), 1);
        assert_eq!(nodes2.len(), 1);

        xray.set_app_node_ids(vec![nodes2[0].id.clone()]).unwrap();
        xray.store.set_active(&sub1.id, &nodes1[0].id).unwrap();
        assert_eq!(xray.store.active_subscription_id().as_deref(), Some(sub1.id.as_str()));

        // Deleting sub2 while disconnected removes its nodes without disturbing sub1 active pointer.
        xray.remove_subscription(&sub2.id).unwrap();
        assert_eq!(xray.store.active_subscription_id().as_deref(), Some(sub1.id.as_str()));
        assert!(xray.store.list_nodes_for_subscription(&sub2.id).unwrap().is_empty());

        // Deleting active sub1 clears active node & subscription cleanly.
        xray.remove_subscription(&sub1.id).unwrap();
        assert!(xray.store.active_subscription_id().is_none());
        assert!(xray.store.active_node_id().is_none());

        let _ = std::fs::remove_dir_all(&temp);
    }
}
