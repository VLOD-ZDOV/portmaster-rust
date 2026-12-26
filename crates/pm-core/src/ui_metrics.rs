//! Live UI flavor inventory, memory telemetry (RSS/PSS), and web-port status.

#[cfg(target_os = "linux")]
use std::collections::HashSet;
use std::path::{Path, PathBuf};
#[cfg(target_os = "linux")]
use std::sync::{Mutex, OnceLock};
use std::sync::Arc;
#[cfg(target_os = "linux")]
use std::time::{Duration, Instant};

use pm_api::{Api, Endpoint, PERMIT_ADMIN, PERMIT_USER};
use pm_config::Config;
use serde::Serialize;
use serde_json::json;

use crate::service::{CFG_GITHUB_RELEASE_REPO, CFG_KEEP_API_PORT_OPEN, CFG_UI_FLAVOR};
use crate::ui::{find_qt_binary, find_rust_ui_dir, ApiPortController, PILOT_ASSET_DIR, RUST_UI_ASSET_DIR};

/// Known benchmark baselines measured cleanly on a Linux workstation.
const ANGULAR_BENCHMARK_TAB_MB: f64 = 142.2;
const ANGULAR_BENCHMARK_TAURI_MB: f64 = 603.2;
const RUST_WASM_BENCHMARK_TAB_MB: f64 = 73.6;
const QT_BENCHMARK_MB: f64 = 140.6;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UiFlavorInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub kind: &'static str,
    pub installed: bool,
    pub running: bool,
    pub active: bool,
    pub live_ram_mb: Option<f64>,
    pub live_rss_mb: Option<f64>,
    pub benchmark_ram_mb: f64,
    pub browser_tab_ram_mb: Option<f64>,
    pub process_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binary_path: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessMemoryInfo {
    pub live_rss_mb: Option<f64>,
    pub live_pss_mb: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UiFlavorsReport {
    pub active_flavor: String,
    pub keep_api_port_open: bool,
    pub api_port_listening: bool,
    pub api_port_address: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unix_socket_path: Option<String>,
    pub flavors: Vec<UiFlavorInfo>,
    pub core_memory: ProcessMemoryInfo,
    pub xray_memory: ProcessMemoryInfo,
}

#[derive(Default, Clone)]
struct LiveStats {
    rss_kb: u64,
    pss_kb: u64,
    has_pss: bool,
    count: usize,
}

impl LiveStats {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn add(&mut self, rss_kb: u64, pss_kb: Option<u64>) {
        self.rss_kb = self.rss_kb.saturating_add(rss_kb);
        if let Some(pss) = pss_kb {
            self.pss_kb = self.pss_kb.saturating_add(pss);
            self.has_pss = true;
        }
        self.count += 1;
    }

    fn effective_mb(&self) -> Option<f64> {
        if self.count == 0 {
            return None;
        }
        let kb = if self.has_pss { self.pss_kb } else { self.rss_kb };
        Some(round1(kb as f64 / 1024.0))
    }

    fn rss_mb(&self) -> Option<f64> {
        if self.count == 0 {
            return None;
        }
        Some(round1(self.rss_kb as f64 / 1024.0))
    }
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

#[cfg(target_os = "linux")]
fn read_proc_rss_pss(pid: u32) -> Option<(u64, Option<u64>)> {
    if let Ok(smaps) = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup")) {
        let mut rss = None;
        let mut pss = None;
        for line in smaps.lines() {
            if let Some(rest) = line.strip_prefix("Rss:") {
                rss = rest.split_whitespace().next().and_then(|s| s.parse::<u64>().ok());
            } else if let Some(rest) = line.strip_prefix("Pss:") {
                pss = rest.split_whitespace().next().and_then(|s| s.parse::<u64>().ok());
            }
        }
        if let Some(r) = rss {
            return Some((r, pss));
        }
    }
    if let Ok(status) = std::fs::read_to_string(format!("/proc/{pid}/status")) {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                if let Some(r) = rest.split_whitespace().next().and_then(|s| s.parse::<u64>().ok()) {
                    return Some((r, None));
                }
            }
        }
    }
    None
}

#[cfg(target_os = "linux")]
#[derive(Clone)]
struct LinuxLiveTelemetry {
    webkit_ui: LiveStats,
    qt_ui: LiveStats,
    core: LiveStats,
    xray: LiveStats,
}

#[cfg(target_os = "linux")]
fn read_proc_ppid(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rparen = stat.rfind(')')?;
    let mut fields = stat[rparen + 1..].split_whitespace();
    let _state = fields.next()?;
    fields.next()?.parse::<u32>().ok()
}

#[cfg(target_os = "linux")]
fn collect_linux_telemetry() -> LinuxLiveTelemetry {
    static CACHE: OnceLock<Mutex<Option<(Instant, LinuxLiveTelemetry)>>> = OnceLock::new();
    const CACHE_TTL: Duration = Duration::from_secs(4);

    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock() {
        if let Some((at, ref snap)) = *guard {
            if at.elapsed() < CACHE_TTL {
                return snap.clone();
            }
        }
    }

    let mut telemetry = LinuxLiveTelemetry {
        webkit_ui: LiveStats::default(),
        qt_ui: LiveStats::default(),
        core: LiveStats::default(),
        xray: LiveStats::default(),
    };
    let my_pid = std::process::id();

    let Ok(entries) = std::fs::read_dir("/proc") else {
        return telemetry;
    };

    let mut portmaster_pids = HashSet::new();
    let mut webkit_candidates = Vec::new();

    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Ok(pid) = name.parse::<u32>() else {
            continue;
        };

        if pid == my_pid {
            if let Some((rss, pss)) = read_proc_rss_pss(pid) {
                telemetry.core.add(rss, pss);
            }
            continue;
        }

        // Read the short 16-byte comm name first so we skip ~98% of unrelated PIDs
        // without opening cmdline or smaps_rollup.
        let Ok(comm_raw) = std::fs::read_to_string(format!("/proc/{pid}/comm")) else {
            continue;
        };
        let comm = comm_raw.trim();

        if comm == "portmaster-qt" {
            if let Some((rss, pss)) = read_proc_rss_pss(pid) {
                telemetry.qt_ui.add(rss, pss);
            }
        } else if comm == "xray-rust" {
            if let Some((rss, pss)) = read_proc_rss_pss(pid) {
                telemetry.xray.add(rss, pss);
            }
        } else if comm == "portmaster" || comm == "portmaster-app" {
            let cmdline = std::fs::read(format!("/proc/{pid}/cmdline"))
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_default();
            if !cmdline.contains("portmaster-core") && !cmdline.contains("portmaster-qt") {
                portmaster_pids.insert(pid);
                if let Some((rss, pss)) = read_proc_rss_pss(pid) {
                    telemetry.webkit_ui.add(rss, pss);
                }
            }
        } else if comm.starts_with("WebKit") {
            webkit_candidates.push(pid);
        }
    }

    for pid in webkit_candidates {
        if let Some(ppid) = read_proc_ppid(pid) {
            if portmaster_pids.contains(&ppid) {
                if let Some((rss, pss)) = read_proc_rss_pss(pid) {
                    telemetry.webkit_ui.add(rss, pss);
                }
            }
        }
    }

    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), telemetry.clone()));
    }

    telemetry
}

pub fn build_flavors_report(
    config: &Arc<Config>,
    data_dir: &Path,
    bin_dir: &Path,
    port_ctrl: &ApiPortController,
    unix_socket_path: Option<&PathBuf>,
) -> UiFlavorsReport {
    let default_flavor = if cfg!(windows) { "angular" } else { "qt" };
    let active_flavor = config.get_as_string(CFG_UI_FLAVOR, default_flavor)();
    let keep_api_port_open = if cfg!(unix) {
        config.get_as_bool(CFG_KEEP_API_PORT_OPEN, true)()
    } else {
        true
    };

    let angular_installed = bin_dir.join("portmaster.zip").is_file();

    let rust_dir = find_rust_ui_dir(data_dir, bin_dir);
    let rust_installed = rust_dir.join("index.html").is_file();

    let qt_bin = find_qt_binary(bin_dir, data_dir);
    let qt_installed = qt_bin.is_some();

    #[cfg(target_os = "linux")]
    let (webkit_live, qt_live, core_live, xray_live) = {
        let t = collect_linux_telemetry();
        (t.webkit_ui, t.qt_ui, t.core, t.xray)
    };
    #[cfg(not(target_os = "linux"))]
    let (webkit_live, qt_live, core_live, xray_live) = (
        LiveStats::default(),
        LiveStats::default(),
        LiveStats::default(),
        LiveStats::default(),
    );

    let webkit_runs_rust = active_flavor == "rust-wasm";
    // Do not attribute Tauri tray / WebKit memory to Angular when Angular is uninstalled.
    let (angular_live_pss, angular_live_rss, angular_procs) =
        if angular_installed && !webkit_runs_rust && webkit_live.count > 0 {
            (webkit_live.effective_mb(), webkit_live.rss_mb(), webkit_live.count)
        } else {
            (None, None, 0)
        };
    let (rust_live_pss, rust_live_rss, rust_procs) =
        if rust_installed && webkit_runs_rust && webkit_live.count > 0 {
            (webkit_live.effective_mb(), webkit_live.rss_mb(), webkit_live.count)
        } else {
            (None, None, 0)
        };

    UiFlavorsReport {
        active_flavor: active_flavor.clone(),
        keep_api_port_open,
        api_port_listening: port_ctrl.is_listening(),
        api_port_address: port_ctrl.listen_addr().to_string(),
        unix_socket_path: unix_socket_path.map(|p| p.to_string_lossy().into_owned()),
        flavors: vec![
            UiFlavorInfo {
                id: "angular",
                name: "Angular Web UI",
                kind: "Web (Tauri WebKit/WebView2 or Browser)",
                installed: angular_installed,
                running: angular_procs > 0,
                active: active_flavor == "angular",
                live_ram_mb: angular_live_pss,
                live_rss_mb: angular_live_rss,
                benchmark_ram_mb: ANGULAR_BENCHMARK_TAURI_MB,
                browser_tab_ram_mb: Some(ANGULAR_BENCHMARK_TAB_MB),
                process_count: angular_procs,
                url: Some("/ui/modules/portmaster/"),
                binary_path: None,
            },
            UiFlavorInfo {
                id: "rust-wasm",
                name: "Rust WASM (Leptos)",
                kind: "WASM (WebAssembly in Browser or WebView)",
                installed: rust_installed,
                running: rust_procs > 0,
                active: active_flavor == "rust-wasm",
                live_ram_mb: rust_live_pss,
                live_rss_mb: rust_live_rss,
                benchmark_ram_mb: RUST_WASM_BENCHMARK_TAB_MB,
                browser_tab_ram_mb: Some(RUST_WASM_BENCHMARK_TAB_MB),
                process_count: rust_procs,
                url: Some("/rust/"),
                binary_path: Some(rust_dir.to_string_lossy().into_owned()),
            },
            UiFlavorInfo {
                id: "qt",
                name: "Qt 6 Native Desktop",
                kind: "Native C++/Qt (Zero WebKit / Zero Browser)",
                installed: qt_installed,
                running: qt_live.count > 0,
                active: active_flavor == "qt",
                live_ram_mb: qt_live.effective_mb(),
                live_rss_mb: qt_live.rss_mb(),
                benchmark_ram_mb: QT_BENCHMARK_MB,
                browser_tab_ram_mb: None,
                process_count: qt_live.count,
                url: None,
                binary_path: qt_bin.map(|p| p.to_string_lossy().into_owned()),
            },
        ],
        core_memory: ProcessMemoryInfo {
            live_rss_mb: core_live.rss_mb(),
            live_pss_mb: core_live.effective_mb(),
        },
        xray_memory: ProcessMemoryInfo {
            live_rss_mb: xray_live.rss_mb(),
            live_pss_mb: xray_live.effective_mb(),
        },
    }
}

pub fn register_ui_control_api(
    api: &Api,
    config: Arc<Config>,
    data_dir: PathBuf,
    bin_dir: PathBuf,
    port_ctrl: Arc<ApiPortController>,
    unix_socket_path: Option<PathBuf>,
) -> pm_api::Result<()> {
    let cfg_read = Arc::clone(&config);
    let data_read = data_dir.clone();
    let bin_read = bin_dir.clone();
    let ctrl_read = Arc::clone(&port_ctrl);
    let sock_read = unix_socket_path.clone();

    api.register_endpoint(
        Endpoint::new(
            "ui/flavors",
            "Available UI Flavors & RAM Metrics",
            "Lists Angular, Rust WASM, and Qt GUI options along with live and benchmark RAM usage.",
        )
        .with_read(PERMIT_USER)
        .with_struct(move |_| {
            let report = build_flavors_report(
                &cfg_read,
                &data_read,
                &bin_read,
                &ctrl_read,
                sock_read.as_ref(),
            );
            serde_json::to_value(report).map_err(pm_api::ApiError::Json)
        }),
    )?;

    let cfg_flavor = Arc::clone(&config);
    let data_flavor = data_dir.clone();
    // Serialize flavor changes with installs and removals, including fallback selection.
    let ui_lock = Arc::new(std::sync::Mutex::new(()));
    let flavor_lock = Arc::clone(&ui_lock);
    let install_lock = Arc::clone(&ui_lock);
    let bin_flavor = bin_dir.clone();
    let ctrl_flavor = Arc::clone(&port_ctrl);
    let sock_flavor = unix_socket_path.clone();

    api.register_endpoint(
        Endpoint::new(
            "ui/flavor",
            "Set Active UI Flavor",
            "Switches core/uiFlavor between angular, rust-wasm, and qt.",
        )
        .with_write(PERMIT_ADMIN)
        .with_write_method("POST")
        .with_struct(move |request| {
            let payload: serde_json::Value = request.body_json()?;
            let flavor = payload
                .get("flavor")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if !matches!(flavor.as_str(), "angular" | "rust-wasm" | "qt") {
                return Err(pm_api::ApiError::WithStatus {
                    status: 400,
                    message: "flavor must be one of: angular, rust-wasm, qt".to_string(),
                });
            }
            let _guard = flavor_lock.lock().unwrap_or_else(|e| e.into_inner());
            if !ui_installed(&flavor, &data_flavor, &bin_flavor) {
                return Err(pm_api::ApiError::Message("UI is not installed".into()).with_status(409));
            }
            cfg_flavor
                .set_config_option(CFG_UI_FLAVOR, serde_json::Value::String(flavor))
                .map_err(|e| pm_api::ApiError::Message(e.to_string()).with_status(400))?;
            let report = build_flavors_report(
                &cfg_flavor,
                &data_flavor,
                &bin_flavor,
                &ctrl_flavor,
                sock_flavor.as_ref(),
            );
            serde_json::to_value(report).map_err(pm_api::ApiError::Json)
        }),
    )?;

    let cfg_port = Arc::clone(&config);
    let ctrl_port = Arc::clone(&port_ctrl);
    api.register_endpoint(
        Endpoint::new(
            "core/api-port",
            "Control HTTP/WebSocket API Port State",
            "Toggles whether TCP 127.0.0.1:817 stays open continuously or opens on-demand.",
        )
        .with_write(PERMIT_ADMIN)
        .with_write_method("POST")
        .with_struct(move |request| {
            let payload: serde_json::Value = request.body_json()?;
            if let Some(keep_open) = payload.get("keepOpen").and_then(|v| v.as_bool()) {
                if !cfg!(unix) && !keep_open {
                    return Err(pm_api::ApiError::WithStatus {
                        status: 400,
                        message: "cannot disable TCP API port on platforms without Unix socket IPC"
                            .to_string(),
                    });
                }
                cfg_port
                    .set_config_option(CFG_KEEP_API_PORT_OPEN, serde_json::Value::Bool(keep_open))
                    .map_err(|e| pm_api::ApiError::Message(e.to_string()).with_status(400))?;
                ctrl_port.set_keep_open(keep_open);
            }
            if let Some(lease) = payload.get("lease").and_then(|v| v.as_str()) {
                match lease {
                    "open" => ctrl_port.set_web_lease(true),
                    "close" => ctrl_port.set_web_lease(false),
                    _ => {
                        return Err(pm_api::ApiError::WithStatus {
                            status: 400,
                            message: "lease must be 'open' or 'close'".to_string(),
                        });
                    }
                }
            }
            Ok(json!({
                "keepApiPortOpen": ctrl_port.keep_open(),
                "apiPortListening": ctrl_port.is_listening(),
                "address": ctrl_port.listen_addr().to_string(),
            }))
        }),
    )?;

    let cfg_inst = Arc::clone(&config);
    let data_inst = data_dir.clone();
    let bin_inst = bin_dir.clone();
    let ctrl_inst = Arc::clone(&port_ctrl);
    let sock_inst = unix_socket_path.clone();
    let archives_inst = api.ui_archives();
    api.register_endpoint(
        Endpoint::new(
            "ui/install",
            "Download Optional UI Bundle",
            "Downloads and installs optional Angular (portmaster.zip) or Rust WASM (rust-ui.zip) bundles from release assets.",
        )
        .with_write(PERMIT_ADMIN)
        .with_write_method("POST")
        .with_struct(move |request| {
            let payload: serde_json::Value = request.body_json()?;
            let flavor = payload.get("flavor").and_then(|v| v.as_str()).unwrap_or("").trim();
            if !matches!(flavor, "angular" | "rust-wasm") {
                return Err(pm_api::ApiError::WithStatus {
                    status: 400,
                    message: "installable flavor must be 'angular' or 'rust-wasm'".to_string(),
                });
            }
            let _guard = install_lock.lock().unwrap_or_else(|e| e.into_inner());
            let repo = cfg_inst.get_as_string(CFG_GITHUB_RELEASE_REPO, "VLOD-ZDOV/portmaster-rust")();
            if let Some(arch) = &archives_inst {
                arch.close_archives();
            }
            install_ui_bundle_from_github(&repo, flavor, &data_inst, &bin_inst)
                .map_err(|msg| pm_api::ApiError::Message(msg).with_status(502))?;
            if let Some(arch) = &archives_inst {
                arch.close_archives();
            }
            // Only explicit, successful reinstall opts this interface back into updates.
            set_ui_removed(&data_inst, flavor, false)?;
            let report = build_flavors_report(&cfg_inst, &data_inst, &bin_inst, &ctrl_inst, sock_inst.as_ref());
            serde_json::to_value(report).map_err(pm_api::ApiError::Json)
        }),
    )?;

    let cfg_uninst = Arc::clone(&config);
    let data_uninst = data_dir.clone();
    let bin_uninst = bin_dir.clone();
    let ctrl_uninst = Arc::clone(&port_ctrl);
    let sock_uninst = unix_socket_path.clone();
    let archives_uninst = api.ui_archives();
    api.register_endpoint(
        Endpoint::new(
            "ui/uninstall",
            "Remove Optional UI Bundle",
            "Deletes downloaded optional Angular or Rust WASM UI files and falls back to an installed flavor if active.",
        )
        .with_write(PERMIT_ADMIN)
        .with_write_method("POST")
        .with_struct(move |request| {
            let payload: serde_json::Value = request.body_json()?;
            let flavor = payload.get("flavor").and_then(|v| v.as_str()).unwrap_or("").trim();
            if !matches!(flavor, "angular" | "rust-wasm") {
                return Err(pm_api::ApiError::Message("expected angular or rust-wasm".into()).with_status(400));
            }
            let _guard = ui_lock.lock().unwrap_or_else(|e| e.into_inner());
            let active = cfg_uninst.get_as_string(CFG_UI_FLAVOR, if cfg!(windows) { "angular" } else { "qt" })();
            let fallback = ["qt", "angular", "rust-wasm"].into_iter()
                .find(|f| *f != flavor && ui_installed(f, &data_uninst, &bin_uninst));
            if fallback.is_none() && ui_installed(flavor, &data_uninst, &bin_uninst) {
                return Err(pm_api::ApiError::Message("cannot remove the last installed UI".into()).with_status(409));
            }
            if let Some(next) = fallback.filter(|_| active == flavor || !ui_installed(&active, &data_uninst, &bin_uninst)) {
                cfg_uninst.set_config_option(CFG_UI_FLAVOR, json!(next))
                    .map_err(|e| pm_api::ApiError::Message(e.to_string()).with_status(500))?;
            }
            set_ui_removed(&data_uninst, flavor, true)?;
            if let Some(arch) = &archives_uninst { arch.close_archives(); }
            let removed = remove_optional_ui(flavor, &data_uninst, &bin_uninst);
            if let Some(arch) = &archives_uninst { arch.close_archives(); }
            removed?;
            let report = build_flavors_report(&cfg_uninst, &data_uninst, &bin_uninst, &ctrl_uninst, sock_uninst.as_ref());
            serde_json::to_value(report).map_err(pm_api::ApiError::Json)
        }),
    )?;

    Ok(())
}

fn ui_installed(flavor: &str, data: &Path, bin: &Path) -> bool {
    match flavor {
        "angular" => bin.join("portmaster.zip").is_file(),
        "rust-wasm" => find_rust_ui_dir(data, bin).join("index.html").is_file(),
        "qt" => find_qt_binary(bin, data).is_some(),
        _ => false,
    }
}

fn ui_io_error(e: std::io::Error) -> pm_api::ApiError {
    pm_api::ApiError::Message(format!("UI files: {e}")).with_status(500)
}

// Both release patchers read these markers even when the service is stopped.
fn set_ui_removed(data: &Path, flavor: &str, removed: bool) -> Result<(), pm_api::ApiError> {
    let dir = data.join("ui-disabled");
    let marker = dir.join(flavor);
    if removed {
        std::fs::create_dir_all(&dir).map_err(ui_io_error)?;
        std::fs::OpenOptions::new().create_new(true).write(true).open(&marker)
            .map(|_| ()).or_else(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists && marker.is_file() { Ok(()) }
                else { Err(ui_io_error(e)) }
            })
    } else {
        remove_ui_path(&marker, false)
    }
}

fn remove_ui_path(path: &Path, directory: bool) -> Result<(), pm_api::ApiError> {
    let result = if directory && !path.is_symlink() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    match result {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(ui_io_error(e)),
    }
}

fn remove_optional_ui(flavor: &str, data: &Path, bin: &Path) -> Result<(), pm_api::ApiError> {
    for root in [bin, data] {
        let names = match flavor {
            "angular" => ["portmaster.zip", "assets.zip"],
            "rust-wasm" => [RUST_UI_ASSET_DIR, PILOT_ASSET_DIR],
            _ => return Err(pm_api::ApiError::Message("invalid flavor".into()).with_status(400)),
        };
        for name in names {
            remove_ui_path(&root.join(name), flavor == "rust-wasm")?;
        }
    }
    if flavor == "angular" {
        let ui = data.join("ui");
        if !ui.is_symlink() && !ui.join("modules").is_symlink() {
            remove_ui_path(&ui.join("modules/portmaster"), true)?;
        }
    }
    Ok(())
}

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

fn download_verified_release_asset(
    client: &pm_updates::HttpsClient,
    repo: &str,
    tag: &str,
    assets: &[serde_json::Value],
    asset_name: &str,
    max_bytes: usize,
) -> std::result::Result<Vec<u8>, String> {
    use pm_updates::HttpClient;
    use sha2::{Digest, Sha256};

    let asset = assets
        .iter()
        .find(|a| a.get("name").and_then(|n| n.as_str()) == Some(asset_name))
        .ok_or_else(|| format!("asset {asset_name} not found in release {tag}"))?;
    let dl_url = format!("https://github.com/{repo}/releases/download/{tag}/{asset_name}");
    let bytes = client.get(&dl_url)?;
    if bytes.is_empty() || bytes.len() > max_bytes {
        return Err(format!(
            "downloaded {asset_name} size {} is out of range",
            bytes.len()
        ));
    }

    let expected_sha = if let Some(digest) = asset
        .get("digest")
        .and_then(|d| d.as_str())
        .and_then(|d| d.strip_prefix("sha256:"))
    {
        digest.trim().to_string()
    } else {
        // Fall back to the release's `<asset>.sha256` sidecar file; never accept unverified bytes.
        let sha_name = format!("{asset_name}.sha256");
        let sha_exists = assets
            .iter()
            .any(|a| a.get("name").and_then(|n| n.as_str()) == Some(sha_name.as_str()));
        if !sha_exists {
            return Err(format!("missing SHA-256 digest for {asset_name} in release {tag}"));
        }
        let sha_url = format!("https://github.com/{repo}/releases/download/{tag}/{sha_name}");
        let sha_raw = client.get(&sha_url)?;
        let sha_text = String::from_utf8_lossy(&sha_raw);
        let token = sha_text
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("invalid SHA-256 sidecar format for {asset_name}"));
        }
        token
    };

    let actual = hex::encode(Sha256::digest(&bytes));
    if !actual.eq_ignore_ascii_case(&expected_sha) {
        return Err(format!("SHA-256 checksum mismatch for {asset_name}"));
    }
    Ok(bytes)
}

fn install_ui_bundle_from_github(
    repo: &str,
    flavor: &str,
    data_dir: &Path,
    bin_dir: &Path,
) -> std::result::Result<(), String> {
    use pm_updates::HttpClient;
    use std::io::{Cursor, Read};

    let repo = repo.trim();
    if !is_valid_github_repo(repo) {
        return Err("invalid core/updates/githubRepo".to_string());
    }
    let client = pm_updates::HttpsClient::new();
    let release_url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let raw_meta = client.get(&release_url)?;
    let release: serde_json::Value = serde_json::from_slice(&raw_meta)
        .map_err(|e| format!("invalid GitHub release metadata: {e}"))?;
    let tag = release
        .get("tag_name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|t| !t.is_empty() && !t.contains('/') && *t != "." && *t != "..")
        .ok_or_else(|| "release metadata missing tag_name".to_string())?;
    let assets = release
        .get("assets")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "release contains no assets".to_string())?;

    std::fs::create_dir_all(bin_dir).map_err(|e| format!("create bin_dir: {e}"))?;

    if flavor == "angular" {
        let bytes = download_verified_release_asset(
            &client,
            repo,
            tag,
            assets,
            "portmaster.zip",
            96 * 1024 * 1024,
        )?;
        let mut archive = zip::ZipArchive::new(Cursor::new(&bytes))
            .map_err(|e| format!("downloaded portmaster.zip is invalid: {e}"))?;
        if archive.by_name("index.html").is_err() {
            return Err("portmaster.zip is missing index.html".to_string());
        }
        let final_path = bin_dir.join("portmaster.zip");
        pm_utils::renameio::write_file(&final_path, &bytes, 0o644)
            .map_err(|e| format!("install portmaster.zip: {e}"))?;

        // Also install assets.zip alongside portmaster.zip if missing and present in release.
        if !bin_dir.join("assets.zip").is_file()
            && assets
                .iter()
                .any(|a| a.get("name").and_then(|n| n.as_str()) == Some("assets.zip"))
        {
            let assets_bytes = download_verified_release_asset(
                &client,
                repo,
                tag,
                assets,
                "assets.zip",
                64 * 1024 * 1024,
            )?;
            let assets_final = bin_dir.join("assets.zip");
            pm_utils::renameio::write_file(&assets_final, &assets_bytes, 0o644)
                .map_err(|e| format!("install assets.zip: {e}"))?;
        }

        // Clean up any legacy copies in data_dir so bin_dir stays the single source of truth.
        let legacy_zip = data_dir.join("portmaster.zip");
        if legacy_zip != final_path && legacy_zip.is_file() {
            if let Err(error) = std::fs::remove_file(&legacy_zip) {
                tracing::warn!(%error, path = %legacy_zip.display(), "ui: failed to remove legacy portmaster.zip");
            }
        }
        let legacy_ui = data_dir.join("ui/modules/portmaster");
        if legacy_ui.is_dir() {
            if let Err(error) = std::fs::remove_dir_all(&legacy_ui) {
                tracing::warn!(%error, path = %legacy_ui.display(), "ui: failed to remove legacy extracted angular UI");
            }
        }
        return Ok(());
    }

    let bytes = download_verified_release_asset(
        &client,
        repo,
        tag,
        assets,
        "rust-ui.zip",
        96 * 1024 * 1024,
    )?;
    let mut archive = zip::ZipArchive::new(Cursor::new(&bytes))
        .map_err(|e| format!("downloaded rust-ui.zip is invalid: {e}"))?;
    if archive.len() > 5000 {
        return Err("rust-ui.zip contains too many entries".to_string());
    }
    let dest = bin_dir.join(RUST_UI_ASSET_DIR);
    let tmp_dest = bin_dir.join(format!("{RUST_UI_ASSET_DIR}.tmp"));
    if tmp_dest.exists() {
        let _ = std::fs::remove_dir_all(&tmp_dest);
    }
    std::fs::create_dir_all(&tmp_dest).map_err(|e| format!("create tmp dir: {e}"))?;
    let mut total_uncompressed: u64 = 0;
    const MAX_TOTAL_UNCOMPRESSED: u64 = 128 * 1024 * 1024;
    for i in 0..archive.len() {
        let entry = archive.by_index(i).map_err(|e| format!("read zip entry: {e}"))?;
        let Some(rel) = entry.enclosed_name() else {
            continue;
        };
        total_uncompressed = total_uncompressed.saturating_add(entry.size());
        if total_uncompressed > MAX_TOTAL_UNCOMPRESSED {
            let _ = std::fs::remove_dir_all(&tmp_dest);
            return Err("rust-ui.zip uncompressed size exceeds limit".to_string());
        }
        let out_path = tmp_dest.join(rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out_path).map_err(|e| format!("mkdir: {e}"))?;
        } else {
            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("mkdir parent: {e}"))?;
            }
            let mut file_bytes = Vec::new();
            entry
                .take(MAX_TOTAL_UNCOMPRESSED + 1)
                .read_to_end(&mut file_bytes)
                .map_err(|e| format!("extract file: {e}"))?;
            if file_bytes.len() as u64 > MAX_TOTAL_UNCOMPRESSED {
                let _ = std::fs::remove_dir_all(&tmp_dest);
                return Err("rust-ui.zip entry size exceeds limit".to_string());
            }
            std::fs::write(&out_path, &file_bytes).map_err(|e| format!("write file: {e}"))?;
        }
    }
    if !tmp_dest.join("index.html").is_file() {
        let _ = std::fs::remove_dir_all(&tmp_dest);
        return Err("rust-ui.zip did not extract index.html".to_string());
    }
    let backup_dest = bin_dir.join(format!("{RUST_UI_ASSET_DIR}.old"));
    if backup_dest.exists() {
        let _ = std::fs::remove_dir_all(&backup_dest);
    }
    let moved_old = if dest.exists() {
        std::fs::rename(&dest, &backup_dest)
            .map_err(|e| format!("backup previous rust-ui: {e}"))?;
        true
    } else {
        false
    };
    if let Err(e) = std::fs::rename(&tmp_dest, &dest) {
        if moved_old {
            if let Err(rb_err) = std::fs::rename(&backup_dest, &dest) {
                tracing::error!(
                    %rb_err,
                    backup = %backup_dest.display(),
                    dest = %dest.display(),
                    "ui: failed to roll back previous rust-ui after install failure"
                );
            }
        }
        let _ = std::fs::remove_dir_all(&tmp_dest);
        return Err(format!("install rust-ui: {e}"));
    }
    if moved_old {
        let _ = std::fs::remove_dir_all(&backup_dest);
    }
    let legacy_rust = data_dir.join(RUST_UI_ASSET_DIR);
    if legacy_rust != dest && legacy_rust.is_dir() {
        if let Err(error) = std::fs::remove_dir_all(&legacy_rust) {
            tracing::warn!(%error, path = %legacy_rust.display(), "ui: failed to remove legacy rust-ui copy");
        }
    }
    Ok(())
}
