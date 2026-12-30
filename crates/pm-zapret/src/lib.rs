//! ByeDPI (`hufrea/byedpi`), Zapret v2 (`bol-van/zapret2`), and Flowseal (`Flowseal/zapret-discord-youtube`)
//! DPI bypass integration for Portmaster.

pub mod api;
pub mod autotune;
pub mod downloader;
pub mod error;
pub mod flowseal_parser;
pub mod generator;
pub mod iptables_linux;
pub mod manager;
pub mod model;
pub mod native_dpi;
pub(crate) mod native_fake;
pub mod presets;
pub mod store;
mod udp_probe;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use pm_config::{Config, ConfigOption, PossibleValue};
use pm_database::Databases;
use serde_json::{json, Value};

use crate::autotune::AutoTuneController;
use crate::downloader::{
    byedpi_binary_path, check_updates as compute_zapret_updates, download_byedpi,
    download_flowseal, download_zapret2, installed_tag, zapret2_binary_path,
};
use crate::flowseal_parser::load_flowseal_profiles;
pub use crate::iptables_linux::{cleanup_iptables, MAX_ZAPRET_SLOTS, ZAPRET_MARK_BASE};
use crate::manager::{parse_port_ranges, port_matches_ranges, SlotSpec, ZapretManager};
pub use crate::model::{
    ActiveSlotInfo, AppZapretOverride, AutoTuneCandidateResult, AutoTuneStatus,
    DpiDiagnosticReport, StrategyCheckResult, ZapretFlavor, ZapretProfile, ZapretStatus,
};
use crate::presets::{
    builtin_byedpi_profiles, builtin_native_profiles, builtin_zapret2_profiles,
    default_smart_hostlist,
};
use crate::store::ZapretStore;

pub use error::{Error, Result};

pub const CFG_ZAPRET_ENABLE: &str = "zapret/enable";
pub const CFG_ZAPRET_FLAVOR: &str = "zapret/flavor";
pub const CFG_ZAPRET_AUTO_START: &str = "zapret/autoStart";
pub const CFG_ZAPRET_AUTO_UPDATE: &str = "zapret/autoUpdate";
pub const CFG_ZAPRET_ACTIVE_PROFILE: &str = "zapret/activeProfile";
pub const CFG_ZAPRET_GAME_FILTER: &str = "zapret/gameFilter";
pub const CFG_ZAPRET_CUSTOM_HOSTLIST: &str = "zapret/customHostlist";
pub const CFG_ZAPRET_EXCLUDE_HOSTLIST: &str = "zapret/excludeHostlist";
pub const CFG_ZAPRET_WATCHDOG: &str = "zapret/watchdog";
pub const CFG_ZAPRET_SMART_SCOPE: &str = "zapret/smartScope";

/// Returns the platform-default DPI bypass engine (`byedpi` on Windows to avoid
/// WinDivert conflicts with Portmaster's WFP driver, `zapret2` on Linux).
pub const fn default_flavor_str() -> &'static str {
    if cfg!(windows) {
        "byedpi"
    } else {
        "zapret2"
    }
}

/// Returns the platform-default DPI bypass strategy profile ID.
pub const fn default_profile_id_str() -> &'static str {
    if cfg!(windows) {
        "byedpi-youtube-discord-auto"
    } else {
        "zapret2-youtube-discord-multisplit"
    }
}

pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn extract_ports_from_args(args: &[String]) -> (String, String) {
    let mut tcp = Vec::new();
    let mut udp = Vec::new();
    let mut iter = args.iter().peekable();
    while let Some(arg) = iter.next() {
        if let Some(ports) = arg.strip_prefix("--filter-tcp=") {
            if !ports.trim().is_empty() {
                tcp.push(ports.trim().to_string());
            }
        } else if arg == "--filter-tcp" {
            if let Some(next) = iter.next() {
                if !next.trim().is_empty() {
                    tcp.push(next.trim().to_string());
                }
            }
        } else if let Some(ports) = arg.strip_prefix("--filter-udp=") {
            if !ports.trim().is_empty() {
                udp.push(ports.trim().to_string());
            }
        } else if arg == "--filter-udp" {
            if let Some(next) = iter.next() {
                if !next.trim().is_empty() {
                    udp.push(next.trim().to_string());
                }
            }
        }
    }
    (tcp.join(","), udp.join(","))
}

/// Registers global Zapret configuration options.
pub fn register_options(config: &Config) -> pm_config::Result<()> {
    config.register(
        ConfigOption::new(
            "Enable Zapret DPI Bypass",
            CFG_ZAPRET_ENABLE,
            "Enables ByeDPI (userspace), Zapret v2, or Flowseal DPI circumvention module.",
            pm_config::OPT_TYPE_BOOL,
            Value::Bool(false),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_USER)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(1))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("General")),
    )?;
    config.register(
        ConfigOption::new(
            "Zapret Engine Flavor",
            CFG_ZAPRET_FLAVOR,
            "Selects ByeDPI (userspace, no WinDivert), Zapret v2 (Linux & Windows), or Flowseal (Linux & Windows).",
            pm_config::OPT_TYPE_STRING,
            Value::String(default_flavor_str().to_string()),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_USER)
        .with_possible_values(vec![
            PossibleValue {
                name: "Portmaster DPI (Built-in Rust — No WinDivert)".to_string(),
                description: "Built-in 100% Rust userspace DPI bypass (TLSRec, MultiSplit, FakeTTL, UDP Fake, Auto-Fallback); zero external binaries".to_string(),
                value: Value::String("native".to_string()),
            },
            PossibleValue {
                name: "ByeDPI (Userspace — No WinDivert)".to_string(),
                description: "Userspace SOCKS5 DPI bypass routed via Portmaster; keeps Windows firewall active".to_string(),
                value: Value::String("byedpi".to_string()),
            },
            PossibleValue {
                name: "Zapret v2 (bol-van/zapret2)".to_string(),
                description: "Original Zapret v2 (nfqws2 on Linux, winws2 on Windows)".to_string(),
                value: Value::String("zapret2".to_string()),
            },
            PossibleValue {
                name: "Flowseal".to_string(),
                description: "Flowseal zapret-discord-youtube presets for zapret2".to_string(),
                value: Value::String("flowseal".to_string()),
            },
        ])
        .with_annotation(pm_config::DISPLAY_HINT_ANNOTATION, json!(pm_config::DISPLAY_HINT_ONE_OF))
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(2))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("General")),
    )?;
    config.register(
        ConfigOption::new(
            "Auto-Start Zapret",
            CFG_ZAPRET_AUTO_START,
            "Automatically start Zapret when Portmaster Core boots.",
            pm_config::OPT_TYPE_BOOL,
            Value::Bool(false),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_USER)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(3))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("General")),
    )?;
    config.register(
        ConfigOption::new(
            "Auto-Update Zapret",
            CFG_ZAPRET_AUTO_UPDATE,
            "Automatically check and install SHA-256 verified Zapret updates every 6 hours.",
            pm_config::OPT_TYPE_BOOL,
            Value::Bool(true),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_USER)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(4))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("General")),
    )?;
    config.register(
        ConfigOption::new(
            "Active Zapret Profile",
            CFG_ZAPRET_ACTIVE_PROFILE,
            "ID of the active global Zapret DPI bypass strategy.",
            pm_config::OPT_TYPE_STRING,
            Value::String(default_profile_id_str().to_string()),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_USER)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(5))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("General")),
    )?;
    config.register(
        ConfigOption::new(
            "Zapret Game Filter",
            CFG_ZAPRET_GAME_FILTER,
            "Extend TCP/UDP bypass ports to 1024-65535 for game servers (Flowseal / Zapret2).",
            pm_config::OPT_TYPE_BOOL,
            Value::Bool(false),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_USER)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(6))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("General")),
    )?;
    config.register(
        ConfigOption::new(
            "Zapret Custom Hostlist",
            CFG_ZAPRET_CUSTOM_HOSTLIST,
            "Additional domains included in Zapret DPI bypass.",
            pm_config::OPT_TYPE_STRING_ARRAY,
            Value::Array(Vec::new()),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_EXPERT)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(7))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("General")),
    )?;
    config.register(
        ConfigOption::new(
            "Zapret Excluded Hostlist",
            CFG_ZAPRET_EXCLUDE_HOSTLIST,
            "Domains excluded from Zapret DPI bypass.",
            pm_config::OPT_TYPE_STRING_ARRAY,
            Value::Array(Vec::new()),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_EXPERT)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(8))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("General")),
    )?;
    config.register(
        ConfigOption::new(
            "Zapret Watchdog Self-Healing",
            CFG_ZAPRET_WATCHDOG,
            "Automatically checks YouTube/Discord reachability and switches to the next working strategy when failures persist.",
            pm_config::OPT_TYPE_BOOL,
            Value::Bool(false),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_USER)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(9))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("General")),
    )?;
    config.register(
        ConfigOption::new(
            "Zapret Smart Domain Scope",
            CFG_ZAPRET_SMART_SCOPE,
            "Apply DPI bypass only to curated blocked/throttled domains (YouTube, Discord, etc.) and custom hostlists so banking and unaffected websites stay untouched.",
            pm_config::OPT_TYPE_BOOL,
            Value::Bool(true),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_USER)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(10))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("General")),
    )?;
    Ok(())
}

type SlotPlan = (Vec<SlotSpec>, HashMap<String, Option<u8>>, Vec<String>);

type RoutingChangedCallback = Arc<dyn Fn() + Send + Sync>;

/// Hooks used on Windows to pause Portmaster's WFP driver while Zapret's
/// WinDivert process is running (both drivers conflict at the same layer).
struct FirewallHooks {
    is_running: Arc<dyn Fn() -> bool + Send + Sync>,
    stop: Arc<dyn Fn() + Send + Sync>,
    start: Arc<dyn Fn() -> std::result::Result<(), String> + Send + Sync>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AppliedState {
    flavor: ZapretFlavor,
    active_profile_id: String,
    include_global: bool,
    game_filter: bool,
    smart_scope: bool,
    custom_hostlist: Vec<String>,
    exclude_hostlist: Vec<String>,
    app_overrides: Vec<AppZapretOverride>,
}

/// Keep connmarks attached to unchanged application strategies when another
/// application is added, removed, or reordered. Slot zero belongs to the
/// global strategy whenever it is enabled.
fn preserve_slots(
    old: &AppliedState,
    previous: &HashMap<String, Option<u8>>,
    new: &AppliedState,
    specs: &mut [SlotSpec],
    apps: &mut HashMap<String, Option<u8>>,
) {
    let mut reserved = [false; MAX_ZAPRET_SLOTS];
    let mut assigned = [None; MAX_ZAPRET_SLOTS];
    if new.include_global {
        reserved[0] = true;
        assigned[0] = Some(0);
    }
    let mut by_key = HashMap::new();
    for ov in &old.app_overrides {
        let Some(Some(slot)) = previous.get(&ov.app_id) else {
            continue;
        };
        if *slot == 0 && old.include_global {
            continue;
        }
        let id = if ov.profile_id.trim().is_empty() {
            &old.active_profile_id
        } else {
            ov.profile_id.trim()
        };
        by_key.insert((id, ov.custom_args.trim()), *slot);
    }
    for ov in &new.app_overrides {
        let Some(Some(slot)) = apps.get(&ov.app_id) else {
            continue;
        };
        if assigned[*slot as usize].is_some() {
            continue;
        }
        let id = if ov.profile_id.trim().is_empty() {
            &new.active_profile_id
        } else {
            ov.profile_id.trim()
        };
        if let Some(&prior) = by_key.get(&(id, ov.custom_args.trim())) {
            if !reserved[prior as usize] {
                assigned[*slot as usize] = Some(prior);
                reserved[prior as usize] = true;
            }
        }
    }
    for spec in specs {
        let slot = assigned[spec.slot as usize].get_or_insert_with(|| {
            let index = reserved
                .iter()
                .position(|taken| !taken)
                .expect("plan respects slot limit");
            reserved[index] = true;
            index as u8
        });
        spec.slot = *slot;
    }
    for slot in apps.values_mut().flatten() {
        *slot = assigned[*slot as usize].expect("every mapped slot has a specification");
    }
}

#[derive(Debug, Clone)]
struct ByeDpiSlotRoute {
    port: u16,
    tcp_ports: Vec<(u16, u16)>,
    udp_ports: Vec<(u16, u16)>,
}

#[derive(Debug, Clone)]
struct WatchdogState {
    status: String,
    last_check: i64,
    last_switch: Option<String>,
    consecutive_failures: u32,
    tried_ids: HashSet<String>,
}

impl Default for WatchdogState {
    fn default() -> Self {
        Self {
            status: "disabled".to_string(),
            last_check: 0,
            last_switch: None,
            consecutive_failures: 0,
            tried_ids: HashSet::new(),
        }
    }
}

/// Main Zapret / ByeDPI service integrated into `pm-core`.
pub struct Zapret {
    pub config: Arc<Config>,
    pub store: ZapretStore,
    pub manager: ZapretManager,
    pub autotune: AutoTuneController,
    pub data_dir: PathBuf,
    pub bin_dir: PathBuf,
    app_overrides: RwLock<Vec<AppZapretOverride>>,
    app_slots: RwLock<HashMap<String, Option<u8>>>,
    global_slot_active: AtomicBool,
    byedpi_active: AtomicBool,
    byedpi_routes: RwLock<HashMap<u8, ByeDpiSlotRoute>>,
    byedpi_ports: RwLock<HashSet<u16>>,
    byedpi_exclude_hosts: RwLock<Vec<String>>,
    runtime_ready: AtomicBool,
    applied_state: Mutex<Option<AppliedState>>,
    deferred_state: Mutex<Option<AppliedState>>,
    install_lock: Mutex<()>,
    on_routing_changed: RwLock<Option<RoutingChangedCallback>>,
    firewall_hooks: RwLock<Option<FirewallHooks>>,
    firewall_paused: AtomicBool,
    update_cache: Mutex<Option<(i64, Value)>>,
    watchdog: Mutex<WatchdogState>,
}

impl Zapret {
    pub fn new(
        config: &Arc<Config>,
        databases: &Arc<Databases>,
        data_dir: PathBuf,
        bin_dir: PathBuf,
        active_pids: Arc<RwLock<HashSet<u32>>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            config: Arc::clone(config),
            store: ZapretStore::new(databases).expect("register zapret database"),
            manager: ZapretManager::new(bin_dir.clone(), data_dir.clone(), active_pids),
            autotune: AutoTuneController::default(),
            data_dir,
            bin_dir,
            app_overrides: RwLock::new(Vec::new()),
            app_slots: RwLock::new(HashMap::new()),
            global_slot_active: AtomicBool::new(false),
            byedpi_active: AtomicBool::new(false),
            byedpi_routes: RwLock::new(HashMap::new()),
            byedpi_ports: RwLock::new(HashSet::new()),
            byedpi_exclude_hosts: RwLock::new(Vec::new()),
            runtime_ready: AtomicBool::new(false),
            applied_state: Mutex::new(None),
            deferred_state: Mutex::new(None),
            install_lock: Mutex::new(()),
            on_routing_changed: RwLock::new(None),
            firewall_hooks: RwLock::new(None),
            firewall_paused: AtomicBool::new(false),
            update_cache: Mutex::new(None),
            watchdog: Mutex::new(WatchdogState::default()),
        })
    }

    /// Registers callbacks to pause/resume the Portmaster firewall driver while
    /// Zapret runs. Wired only on Windows.
    pub fn set_windows_firewall_hooks(
        &self,
        is_running: Arc<dyn Fn() -> bool + Send + Sync>,
        stop: Arc<dyn Fn() + Send + Sync>,
        start: Arc<dyn Fn() -> std::result::Result<(), String> + Send + Sync>,
    ) {
        if let Ok(mut guard) = self.firewall_hooks.write() {
            *guard = Some(FirewallHooks {
                is_running,
                stop,
                start,
            });
        }
    }

    fn firewall_is_running(&self) -> bool {
        let cb = self
            .firewall_hooks
            .read()
            .ok()
            .and_then(|guard| guard.as_ref().map(|hooks| Arc::clone(&hooks.is_running)));
        cb.is_some_and(|cb| cb())
    }

    fn pause_windows_firewall(&self) {
        if self.firewall_paused.load(Ordering::SeqCst) {
            return;
        }
        let (is_running, stop) = {
            let Ok(guard) = self.firewall_hooks.read() else {
                return;
            };
            let Some(hooks) = guard.as_ref() else {
                return;
            };
            (Arc::clone(&hooks.is_running), Arc::clone(&hooks.stop))
        };
        if !is_running() {
            return;
        }
        tracing::warn!(
            "zapret: stopping Portmaster firewall/kext to avoid WinDivert conflict; \
             Portmaster protection is inactive until Zapret stops"
        );
        stop();
        self.firewall_paused.store(true, Ordering::SeqCst);
    }

    fn resume_windows_firewall(&self) {
        if !self.firewall_paused.swap(false, Ordering::SeqCst) {
            return;
        }
        let start = {
            let Ok(guard) = self.firewall_hooks.read() else {
                return;
            };
            let Some(hooks) = guard.as_ref() else {
                return;
            };
            Arc::clone(&hooks.start)
        };
        tracing::info!("zapret: restarting Portmaster firewall/kext after Zapret stopped");
        if let Err(error) = start() {
            tracing::warn!(%error, "zapret: failed to restart Portmaster firewall/kext");
        }
    }

    /// Registers a callback invoked whenever Zapret routing/slots change or stop.
    pub fn set_on_routing_changed(&self, cb: RoutingChangedCallback) {
        if let Ok(mut guard) = self.on_routing_changed.write() {
            *guard = Some(cb);
        }
    }

    fn notify_routing_changed(&self) {
        let cb = self
            .on_routing_changed
            .read()
            .ok()
            .and_then(|guard| guard.as_ref().map(Arc::clone));
        if let Some(cb) = cb {
            cb();
        }
    }

    pub fn register_api(self: &Arc<Self>, api: &pm_api::Api) -> pm_api::Result<()> {
        api::register_api(self, api)
    }

    pub fn is_enabled(&self) -> bool {
        self.config.get_as_bool(CFG_ZAPRET_ENABLE, false)()
    }

    pub fn auto_start_enabled(&self) -> bool {
        self.config.get_as_bool(CFG_ZAPRET_AUTO_START, false)()
    }

    pub fn auto_update_enabled(&self) -> bool {
        self.config.get_as_bool(CFG_ZAPRET_AUTO_UPDATE, true)()
    }

    pub fn game_filter_enabled(&self) -> bool {
        self.config.get_as_bool(CFG_ZAPRET_GAME_FILTER, false)()
    }

    pub fn smart_scope_enabled(&self) -> bool {
        self.config.get_as_bool(CFG_ZAPRET_SMART_SCOPE, true)()
    }

    pub fn flavor(&self) -> ZapretFlavor {
        let raw = self
            .config
            .get_as_string(CFG_ZAPRET_FLAVOR, default_flavor_str())();
        ZapretFlavor::parse(&raw)
    }

    pub fn active_profile_id(&self) -> String {
        self.config
            .get_as_string(CFG_ZAPRET_ACTIVE_PROFILE, default_profile_id_str())()
        .trim()
        .to_string()
    }

    pub fn list_profiles(&self) -> Vec<ZapretProfile> {
        let gf = self.game_filter_enabled();
        let smart = self.smart_scope_enabled();
        let smart_hosts = if smart {
            default_smart_hostlist()
        } else {
            Vec::new()
        };
        let mut out = builtin_native_profiles();
        out.extend(builtin_byedpi_profiles());
        out.extend(builtin_zapret2_profiles());
        for p in &mut out {
            if smart && p.hostlist.is_empty() {
                p.hostlist = smart_hosts.clone();
            }
            if gf {
                p.game_filter = true;
                if !p.tcp_ports.contains("1024-65535") {
                    if p.tcp_ports.trim().is_empty() {
                        p.tcp_ports = "1024-65535".to_string();
                    } else {
                        p.tcp_ports = format!("{},1024-65535", p.tcp_ports);
                    }
                }
                if !p.udp_ports.contains("1024-65535") {
                    if p.udp_ports.trim().is_empty() {
                        p.udp_ports = "1024-65535".to_string();
                    } else {
                        p.udp_ports = format!("{},1024-65535", p.udp_ports);
                    }
                }
            }
        }
        let flowseal_dir = self.data_dir.join("zapret").join("flowseal");
        out.extend(load_flowseal_profiles(&flowseal_dir, gf));
        if let Ok(custom) = self.store.list_custom_profiles() {
            for cp in custom {
                if !out.iter().any(|p| p.id == cp.id) {
                    out.push(cp);
                }
            }
        }
        if let Ok(checks) = self.store.list_checks() {
            for p in &mut out {
                if let Some(chk) = checks.get(&p.id) {
                    p.last_check = Some(chk.clone());
                }
            }
        }
        out
    }

    fn override_enables_zapret(ov: &AppZapretOverride) -> bool {
        let mode = ov.mode.trim().to_ascii_lowercase();
        if mode == "disabled" {
            return false;
        }
        mode == "enabled" || !ov.profile_id.trim().is_empty() || !ov.custom_args.trim().is_empty()
    }

    pub fn supports_per_app_isolation(&self) -> bool {
        if self.flavor().uses_local_proxy() {
            return true;
        }
        #[cfg(target_os = "linux")]
        {
            true
        }
        #[cfg(windows)]
        {
            self.manager.supports_applist(self.flavor())
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            false
        }
    }

    pub fn has_enabled_app_overrides(&self) -> bool {
        self.app_overrides
            .read()
            .map(|list| list.iter().any(Self::override_enables_zapret))
            .unwrap_or(false)
    }

    fn has_actionable_enabled_app_overrides(&self) -> bool {
        let proxy_mode = self.flavor().uses_local_proxy();
        self.app_overrides
            .read()
            .map(|list| {
                list.iter().any(|ov| {
                    Self::override_enables_zapret(ov)
                        && (cfg!(target_os = "linux") || proxy_mode || !ov.process_names.is_empty())
                })
            })
            .unwrap_or(false)
    }

    /// Returns whether Zapret should currently be active: either globally enabled
    /// or requested by at least one per-app override on platforms supporting isolation.
    pub fn should_run(&self) -> bool {
        self.is_enabled()
            || (self.supports_per_app_isolation() && self.has_actionable_enabled_app_overrides())
    }

    /// Computes slot assignments (`0..15`), per-app map, and disabled executable basenames.
    fn plan(&self, desired: &AppliedState) -> Result<SlotPlan> {
        let flavor = desired.flavor;
        let include_global = desired.include_global;
        let profiles = self.list_profiles();
        let resolve = |id: &str, explicit: bool| {
            profiles
                .iter()
                .find(|p| {
                    p.id == id && (p.flavor == flavor || (explicit && cfg!(target_os = "linux")))
                })
                .cloned()
                .ok_or_else(|| Error::ProfileNotFound(format!("{} ({})", id, flavor.as_str())))
        };
        let overrides = desired.app_overrides.clone();
        let mut specs: Vec<SlotSpec> = Vec::new();
        let mut key_to_slot: HashMap<(String, String), usize> = HashMap::new();
        if include_global {
            // Do not insert global_prof into key_to_slot: apps with an explicit
            // per-app strategy stay isolated on slots 1..15 even when their chosen
            // profile happens to match the current global profile, so changing the
            // global strategy later does not shift their slot/connmark.
            specs.push(SlotSpec {
                slot: 0,
                profile: resolve(&desired.active_profile_id, false)?,
                apps_count: 0,
                is_global: true,
                process_names: Vec::new(),
                app_ids: Vec::new(),
            });
        }

        let mut app_map: HashMap<String, Option<u8>> = HashMap::new();
        let mut disabled_processes: Vec<String> = Vec::new();

        for ov in overrides {
            let mode = ov.mode.trim().to_ascii_lowercase();
            if mode == "disabled" {
                app_map.insert(ov.app_id, None);
                merge_process_names(&mut disabled_processes, &ov.process_names);
                continue;
            }
            if !include_global && !Self::override_enables_zapret(&ov) {
                app_map.insert(ov.app_id, None);
                continue;
            }

            let pid_str = ov.profile_id.trim();
            let custom_str = ov.custom_args.trim();
            if include_global && pid_str.is_empty() && custom_str.is_empty() {
                app_map.insert(ov.app_id.clone(), Some(0));
                specs[0].apps_count += 1;
                specs[0].app_ids.push(ov.app_id);
                continue;
            }

            let base_prof = resolve(
                if pid_str.is_empty() {
                    &desired.active_profile_id
                } else {
                    pid_str
                },
                !pid_str.is_empty(),
            )?;

            let key = (base_prof.id.clone(), custom_str.to_string());
            if let Some(&spec_idx) = key_to_slot.get(&key) {
                let existing_slot = specs[spec_idx].slot;
                app_map.insert(ov.app_id.clone(), Some(existing_slot));
                specs[spec_idx].apps_count += 1;
                specs[spec_idx].app_ids.push(ov.app_id);
                merge_process_names(&mut specs[spec_idx].process_names, &ov.process_names);
                continue;
            }

            if specs.len() < MAX_ZAPRET_SLOTS {
                let slot = specs.len() as u8;
                let mut prof = base_prof;
                if !custom_str.is_empty() {
                    let parsed_args = shlex::split(custom_str).ok_or_else(|| {
                        Error::InvalidRequest(format!(
                            "invalid strategy arguments for {}",
                            ov.app_id
                        ))
                    })?;
                    if !parsed_args.is_empty() {
                        let (custom_tcp, custom_udp) = extract_ports_from_args(&parsed_args);
                        if !custom_tcp.is_empty() {
                            prof.tcp_ports = custom_tcp;
                        }
                        if !custom_udp.is_empty() {
                            prof.udp_ports = custom_udp;
                        }
                        prof.args = parsed_args;
                        prof.name = format!("{} (Custom)", prof.name);
                    }
                }
                let spec_idx = specs.len();
                let mut proc_names = Vec::new();
                merge_process_names(&mut proc_names, &ov.process_names);
                key_to_slot.insert(key, spec_idx);
                specs.push(SlotSpec {
                    slot,
                    profile: prof,
                    apps_count: 1,
                    is_global: false,
                    process_names: proc_names,
                    app_ids: vec![ov.app_id.clone()],
                });
                app_map.insert(ov.app_id, Some(slot));
            } else {
                return Err(Error::InvalidRequest(
                    "too many distinct Zapret strategies".into(),
                ));
            }
        }
        Ok((specs, app_map, disabled_processes))
    }

    #[cfg(test)]
    fn compute_slot_plan_for(&self, flavor: ZapretFlavor, global: bool) -> SlotPlan {
        let mut state = self.current_desired_state(global);
        state.flavor = flavor;
        self.plan(&state).unwrap()
    }

    #[cfg(test)]
    fn compute_slot_plan(
        &self,
        flavor: ZapretFlavor,
    ) -> (Vec<SlotSpec>, HashMap<String, Option<u8>>, Vec<String>) {
        self.compute_slot_plan_for(flavor, true)
    }

    /// Returns the Linux Zapret NFQUEUE slot for `app_id`, or `None` when disabled
    /// for this app or when userspace ByeDPI proxy routing is active.
    pub fn slot_for_app(&self, app_id: &str) -> Option<u8> {
        if !self.manager.is_running() {
            return None;
        }
        let slot = match self.app_slots.read().ok()?.get(app_id) {
            Some(opt) => (*opt)?,
            None => self
                .global_slot_active
                .load(Ordering::Acquire)
                .then_some(0)?,
        };
        if self.byedpi_active.load(Ordering::Acquire)
            && self.byedpi_routes.read().ok()?.contains_key(&slot)
        {
            return None;
        }
        Some(slot)
    }

    fn clear_byedpi_routing(&self) {
        self.byedpi_active.store(false, Ordering::Release);
        if let Ok(mut routes) = self.byedpi_routes.write() {
            routes.clear();
        }
        if let Ok(mut ports) = self.byedpi_ports.write() {
            ports.clear();
        }
        if let Ok(mut excludes) = self.byedpi_exclude_hosts.write() {
            excludes.clear();
        }
    }

    fn refresh_byedpi_routing(&self, specs: &[SlotSpec], exclude_hostlist: &[String]) {
        let active_slots = self.manager.active_slots();
        let mut routes: HashMap<u8, ByeDpiSlotRoute> = HashMap::new();
        let mut ports: HashSet<u16> = HashSet::new();
        for info in active_slots {
            if info.port == 0 {
                continue;
            }
            let Some(spec) = specs.iter().find(|s| s.slot == info.slot) else {
                continue;
            };
            ports.insert(info.port);
            routes.insert(
                info.slot,
                ByeDpiSlotRoute {
                    port: info.port,
                    tcp_ports: parse_port_ranges(&spec.profile.tcp_ports),
                    udp_ports: parse_port_ranges(&spec.profile.udp_ports),
                },
            );
        }
        let normalized_excludes: Vec<String> = exclude_hostlist
            .iter()
            .map(|s| s.trim().trim_end_matches('.').to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        let has_routes = !routes.is_empty();
        if let Ok(mut guard) = self.byedpi_routes.write() {
            *guard = routes;
        }
        if let Ok(mut guard) = self.byedpi_ports.write() {
            *guard = ports;
        }
        if let Ok(mut guard) = self.byedpi_exclude_hosts.write() {
            *guard = normalized_excludes;
        }
        self.byedpi_active.store(has_routes, Ordering::Release);
    }

    /// Returns true when Portmaster's local redirect proxy (port 719) must run for ByeDPI.
    pub fn needs_local_proxy(&self) -> bool {
        self.byedpi_active.load(Ordering::Acquire) && self.manager.is_running()
    }

    /// Returns true if `port` belongs to a running ByeDPI child process.
    pub fn is_byedpi_port(&self, port: u16) -> bool {
        port > 0
            && self.byedpi_active.load(Ordering::Acquire)
            && self
                .byedpi_ports
                .read()
                .ok()
                .is_some_and(|ports| ports.contains(&port))
    }

    /// Returns the `socks5://127.0.0.1:<port>` URL if the given connection should be
    /// routed through an active ByeDPI slot.
    pub fn byedpi_proxy_for_connection(
        &self,
        app_id: &str,
        ip_protocol: u8,
        dst_port: u16,
        domain: &str,
    ) -> Option<String> {
        if !self.needs_local_proxy() {
            return None;
        }
        let norm_domain = domain.trim().trim_end_matches('.').to_ascii_lowercase();
        if !norm_domain.is_empty() {
            if let Ok(excludes) = self.byedpi_exclude_hosts.read() {
                if excludes.iter().any(|entry| {
                    norm_domain == *entry
                        || (norm_domain.len() > entry.len()
                            && norm_domain.ends_with(entry.as_str())
                            && norm_domain.as_bytes()[norm_domain.len() - entry.len() - 1] == b'.')
                }) {
                    return None;
                }
            }
        }
        let slot = {
            let guard = self.app_slots.read().ok()?;
            match guard.get(app_id) {
                Some(opt) => (*opt)?,
                None => self
                    .global_slot_active
                    .load(Ordering::Acquire)
                    .then_some(0)?,
            }
        };
        let routes = self.byedpi_routes.read().ok()?;
        let route = routes.get(&slot)?;
        let matches_port = match ip_protocol {
            6 => port_matches_ranges(&route.tcp_ports, dst_port),
            17 => port_matches_ranges(&route.udp_ports, dst_port),
            _ => false,
        };
        matches_port.then(|| format!("socks5://127.0.0.1:{}", route.port))
    }

    fn current_desired_state(&self, include_global: bool) -> AppliedState {
        let mut app_overrides = self
            .app_overrides
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();
        app_overrides.sort_by(|a, b| a.app_id.cmp(&b.app_id));
        AppliedState {
            flavor: self.flavor(),
            active_profile_id: self.active_profile_id(),
            include_global,
            game_filter: self.game_filter_enabled(),
            smart_scope: self.smart_scope_enabled(),
            custom_hostlist: self
                .config
                .get_as_string_array(CFG_ZAPRET_CUSTOM_HOSTLIST, &[])(
            ),
            exclude_hostlist: self
                .config
                .get_as_string_array(CFG_ZAPRET_EXCLUDE_HOSTLIST, &[])(
            ),
            app_overrides,
        }
    }

    fn apply_locked(&self, applied: &mut Option<AppliedState>, include_global: bool) -> Result<()> {
        self.runtime_ready.store(true, Ordering::Release);
        let desired = self.current_desired_state(include_global);
        self.apply_state_locked(applied, desired)
    }

    fn apply_state_locked(
        &self,
        applied: &mut Option<AppliedState>,
        desired: AppliedState,
    ) -> Result<()> {
        let (mut specs, mut app_map, disabled_processes) = self.plan(&desired)?;
        if cfg!(target_os = "linux") {
            if let Some(old) = applied.as_ref() {
                let previous = self.app_slots.read().unwrap_or_else(|e| e.into_inner());
                preserve_slots(old, &previous, &desired, &mut specs, &mut app_map);
            }
        }
        self.deferred_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        self.global_slot_active.store(false, Ordering::Release);
        self.app_slots
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        let has_effective_work =
            if cfg!(target_os = "linux") || desired.flavor.uses_local_proxy() {
                !specs.is_empty()
            } else {
                let applist_ok = self.manager.supports_applist(desired.flavor);
                specs
                    .iter()
                    .any(|s| s.is_global || (applist_ok && !s.process_names.is_empty()))
            };
        if !has_effective_work {
            self.clear_byedpi_routing();
            self.manager.stop();
            *applied = None;
            self.resume_windows_firewall();
            return if specs.is_empty() {
                Ok(())
            } else {
                Err(Error::Process(
                    "no supported application routing slots".into(),
                ))
            };
        }
        if desired.flavor.uses_local_proxy() {
            self.resume_windows_firewall();
        } else {
            self.pause_windows_firewall();
        }
        match self.manager.start_slots(
            desired.flavor,
            &specs,
            &disabled_processes,
            &desired.custom_hostlist,
            &desired.exclude_hostlist,
        ) {
            Ok(()) => {
                if self.manager.is_running() {
                    if specs.iter().any(|s| s.profile.flavor.uses_local_proxy()) {
                        self.refresh_byedpi_routing(&specs, &desired.exclude_hostlist);
                    } else {
                        self.clear_byedpi_routing();
                    }
                    *self.app_slots.write().unwrap_or_else(|e| e.into_inner()) = app_map;
                    self.global_slot_active
                        .store(desired.include_global, Ordering::Release);
                    *applied = Some(desired);
                } else {
                    self.clear_byedpi_routing();
                    *applied = None;
                    self.resume_windows_firewall();
                    return Err(Error::Process("strategy did not start any process".into()));
                }
                Ok(())
            }
            Err(error) => {
                self.clear_byedpi_routing();
                self.global_slot_active.store(false, Ordering::Release);
                *applied = None;
                if !desired.flavor.uses_local_proxy() {
                    self.resume_windows_firewall();
                }
                Err(error)
            }
        }
    }

    /// Updates per-app overrides and reconciles Zapret if active or per-app overrides demand it.
    /// Returns `true` when the override list changed.
    pub fn sync_app_overrides(&self, mut overrides: Vec<AppZapretOverride>) -> bool {
        overrides.sort_by(|a, b| a.app_id.cmp(&b.app_id));
        let changed = {
            let mut guard = self
                .app_overrides
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if *guard == overrides {
                false
            } else {
                *guard = overrides;
                true
            }
        };
        if changed && self.runtime_ready.load(Ordering::Acquire) {
            if self.should_run() {
                if let Err(error) = self.restart() {
                    self.manager
                        .record_error(format!("Could not apply application rules: {error}"));
                    tracing::warn!(%error, "zapret: failed to restart after override change");
                }
            } else if self.manager.is_running() {
                {
                    let mut applied = self.applied_state.lock().unwrap_or_else(|e| e.into_inner());
                    self.clear_byedpi_routing();
                    self.manager.stop();
                    self.global_slot_active.store(false, Ordering::Release);
                    *applied = None;
                }
                self.resume_windows_firewall();
                self.notify_routing_changed();
            } else {
                self.resume_windows_firewall();
            }
        }
        changed
    }

    pub fn start_if_enabled(&self) {
        self.runtime_ready.store(true, Ordering::Release);
        if self.should_run() && self.auto_start_enabled() {
            if let Err(err) = self.restart() {
                tracing::warn!(%err, "zapret: auto-start skipped");
            }
        }
    }

    pub fn start(&self) -> Result<()> {
        self.select_profile(&self.active_profile_id(), Some(self.flavor()), true)
    }

    pub fn stop(&self) {
        self.autotune.cancel.store(true, Ordering::Release);
        {
            let mut applied = self.applied_state.lock().unwrap_or_else(|e| e.into_inner());
            if let Err(error) = self
                .config
                .set_config_option(CFG_ZAPRET_ENABLE, Value::Bool(false))
            {
                tracing::warn!(%error, "zapret: failed to persist zapret/enable=false");
            }
            // Explicit Stop pauses every slot. Keep the rules for the next
            // start, and ignore the config notification generated above.
            *self
                .deferred_state
                .lock()
                .unwrap_or_else(|e| e.into_inner()) =
                Some(self.current_desired_state(self.is_enabled()));
            self.clear_byedpi_routing();
            self.global_slot_active.store(false, Ordering::Release);
            self.app_slots
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
            self.manager.stop();
            *applied = None;
            self.resume_windows_firewall();
        }
        self.notify_routing_changed();
    }

    /// Stops Zapret processes and iptables rules without altering `zapret/enable`
    /// or the Windows firewall pause state.
    fn suspend_processes(&self) {
        let mut applied = self.applied_state.lock().unwrap_or_else(|e| e.into_inner());
        self.clear_byedpi_routing();
        self.global_slot_active.store(false, Ordering::Release);
        self.manager.stop();
        *applied = None;
    }

    /// Pauses Zapret around auto-tune candidate runs while preserving the
    /// firewall pause state so the normal restart/stop path restores it.
    pub fn suspend_for_autotune(&self) {
        self.suspend_processes();
    }

    /// Stops Zapret processes and iptables rules during core shutdown without altering `zapret/enable`.
    pub fn shutdown(&self) {
        self.autotune.cancel.store(true, Ordering::Release);
        self.suspend_processes();
        self.firewall_paused.store(false, Ordering::SeqCst);
    }

    pub fn restart(&self) -> Result<()> {
        let res = {
            let mut applied = self.applied_state.lock().unwrap_or_else(|e| e.into_inner());
            self.apply_locked(&mut applied, self.is_enabled())
        };
        self.notify_routing_changed();
        res
    }

    /// Reconciles running Zapret processes with the current config.
    /// Skips restarting when the effective configuration matches what is already applied.
    pub fn reconcile_from_config(&self) -> Result<()> {
        let mut changed = false;
        let res = {
            let mut applied = self.applied_state.lock().unwrap_or_else(|e| e.into_inner());
            if self
                .deferred_state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                == Some(&self.current_desired_state(self.is_enabled()))
            {
                return Ok(());
            }
            if !self.should_run() {
                if self.manager.is_running() {
                    self.clear_byedpi_routing();
                    self.global_slot_active.store(false, Ordering::Release);
                    self.manager.stop();
                    *applied = None;
                    changed = true;
                }
                self.resume_windows_firewall();
                Ok(())
            } else {
                let desired = self.current_desired_state(self.is_enabled());
                if self.manager.is_running() && applied.as_ref() == Some(&desired) {
                    Ok(())
                } else {
                    changed = true;
                    self.apply_locked(&mut applied, desired.include_global)
                }
            }
        };
        if changed {
            self.notify_routing_changed();
        }
        res
    }

    pub fn select_profile(
        &self,
        id: &str,
        flavor_opt: Option<ZapretFlavor>,
        apply: bool,
    ) -> Result<()> {
        let all = self.list_profiles();
        let found = all
            .into_iter()
            .find(|p| p.id == id && flavor_opt.is_none_or(|f| f == p.flavor))
            .ok_or_else(|| Error::ProfileNotFound(id.to_string()))?;
        self.switch(&found, apply, None)
    }

    fn switch(
        &self,
        found: &ZapretProfile,
        apply: bool,
        verify: Option<(bool, bool, Option<&AppliedState>)>,
    ) -> Result<()> {
        let mut applied = self.applied_state.lock().unwrap_or_else(|e| e.into_inner());
        let previous = applied.clone();
        let old = self.current_desired_state(self.is_enabled());
        if let Some((_, _, Some(expected))) = verify {
            if expected != &old || self.autotune.cancel.load(Ordering::Acquire) {
                return Err(Error::InvalidRequest(
                    "auto-tune cancelled or settings changed".into(),
                ));
            }
        }
        let set = |key, value| {
            self.config
                .set_config_option(key, value)
                .map_err(|e| Error::Config(e.to_string()))
        };
        let result = (|| {
            set(CFG_ZAPRET_FLAVOR, json!(found.flavor.as_str()))?;
            set(CFG_ZAPRET_ACTIVE_PROFILE, json!(found.id))?;
            if !apply {
                *self
                    .deferred_state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) =
                    Some(self.current_desired_state(self.is_enabled()));
                return Ok(());
            }
            set(CFG_ZAPRET_ENABLE, json!(true))?;
            self.apply_locked(&mut applied, true)?;
            if let Some((yt, dc, expected)) = verify {
                if !self
                    .probe_active_strategy(yt, dc)
                    .is_some_and(|r| r.meets(yt, dc))
                {
                    return Err(Error::Process(
                        "strategy failed post-apply HTTPS verification".into(),
                    ));
                }
                let proxy = if found.flavor.uses_local_proxy() {
                    Some(
                        self.active_byedpi_proxy_port()
                            .ok_or_else(|| Error::Process("global proxy unavailable".into()))?,
                    )
                } else {
                    None
                };
                autotune::verify_udp(&self.autotune, proxy, found, &old).map_err(Error::Process)?;
                if expected.is_some() && self.autotune.cancel.load(Ordering::Acquire) {
                    return Err(Error::InvalidRequest("auto-tune cancelled".into()));
                }
            }
            Ok(())
        })();
        let mut result = result;
        if result.is_err() {
            for (key, val) in [
                (CFG_ZAPRET_FLAVOR, json!(old.flavor.as_str())),
                (CFG_ZAPRET_ACTIVE_PROFILE, json!(old.active_profile_id)),
                (CFG_ZAPRET_ENABLE, json!(old.include_global)),
            ] {
                if let Err(error) = set(key, val) {
                    tracing::error!(%error, key, "zapret: failed to restore configuration");
                }
            }
            if apply && (*applied != previous || !self.manager.is_running()) {
                if let Some(prev) = previous {
                    if let Err(err) = self.apply_state_locked(&mut applied, prev) {
                        result = Err(Error::Process(format!(
                            "strategy failed; rollback failed: {err}"
                        )));
                    }
                } else {
                    self.global_slot_active.store(false, Ordering::Release);
                    self.clear_byedpi_routing();
                    self.manager.stop();
                    *applied = None;
                    self.resume_windows_firewall();
                }
            }
        }
        drop(applied);
        if apply {
            self.notify_routing_changed();
        }
        result
    }

    fn tested_profile(
        &self,
        id: &str,
        flavor: Option<ZapretFlavor>,
        require_all_targets: bool,
    ) -> Result<ZapretProfile> {
        let st = self
            .autotune
            .status
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let yt = st.targets.iter().any(|t| t == "youtube");
        let dc = st.targets.iter().any(|t| t == "discord");
        let profile = st
            .results
            .iter()
            .find(|r| {
                r.profile_id == id
                    && if require_all_targets {
                        r.meets_targets(yt, dc)
                    } else {
                        r.youtube_ok || r.discord_ok
                    }
            })
            .and_then(|r| r.profile.clone())
            .filter(|p| flavor.is_none_or(|f| f == p.flavor))
            .ok_or_else(|| Error::ProfileNotFound(id.into()))?;
        drop(st);
        if let Some(current) = self.list_profiles().into_iter().find(|p| p.id == id) {
            if !current.same_definition(&profile) {
                return Err(Error::InvalidRequest(
                    "strategy changed since benchmarking".into(),
                ));
            }
            return Ok(current);
        }
        if profile.builtin
            || !(id.starts_with("gen-")
                || id.starts_with("evolved-")
                || id.starts_with("heavy-")
                || id.starts_with("mut-")
                || id.starts_with("hybrid-")
                || (profile.flavor == ZapretFlavor::ByeDpi && id.starts_with("byedpi-tune-")))
        {
            return Err(Error::ProfileNotFound(id.into()));
        }
        self.store.upsert_profile(profile)
    }

    fn apply_tested(
        &self,
        id: &str,
        flavor: ZapretFlavor,
        yt: bool,
        dc: bool,
        expected: Option<&AppliedState>,
    ) -> Result<()> {
        let profile = self.tested_profile(id, Some(flavor), true)?;
        self.switch(&profile, true, Some((yt, dc, expected)))
    }

    pub fn select_or_save_profile(
        &self,
        id: &str,
        flavor: Option<ZapretFlavor>,
        apply: bool,
    ) -> Result<()> {
        if self.list_profiles().iter().any(|p| p.id == id) {
            return self.select_profile(id, flavor, apply);
        }
        let profile = self.tested_profile(id, flavor, false)?;
        self.switch(&profile, apply, None)
    }

    /// Switches between Portmaster firewall mode (`"portmaster"`) and WinDivert
    /// Zapret mode (`"zapret"`) on Windows.
    pub fn set_windows_mode(&self, mode: &str) -> Result<ZapretStatus> {
        match mode.trim().to_ascii_lowercase().as_str() {
            "portmaster" => {
                if !self.flavor().uses_local_proxy() {
                    self.stop();
                } else {
                    self.resume_windows_firewall();
                }
                Ok(self.status())
            }
            "zapret" => {
                let target_flavor = if !self.flavor().uses_local_proxy() {
                    self.flavor()
                } else if self.data_dir.join("zapret/.flowseal_meta.json").is_file() {
                    ZapretFlavor::Flowseal
                } else {
                    ZapretFlavor::Zapret2
                };
                let id = if target_flavor == self.flavor() {
                    self.active_profile_id()
                } else if target_flavor == ZapretFlavor::Flowseal {
                    "flowseal-general".into()
                } else {
                    "zapret2-youtube-discord-multisplit".into()
                };
                self.select_profile(&id, Some(target_flavor), true)?;
                Ok(self.status())
            }
            _ => Err(Error::InvalidRequest(
                "mode must be 'portmaster' or 'zapret'".into(),
            )),
        }
    }

    pub fn save_custom_profile(&self, profile: ZapretProfile) -> Result<ZapretProfile> {
        if profile.id.trim().is_empty()
            || profile.id == "pm-autotune-scratch"
            || self
                .list_profiles()
                .iter()
                .any(|p| p.id == profile.id && (p.builtin || p.flavor != profile.flavor))
        {
            return Err(Error::InvalidRequest(
                "missing or reserved strategy id".into(),
            ));
        }
        if profile.name.trim().is_empty() {
            return Err(Error::InvalidRequest("profile name cannot be empty".into()));
        }
        if profile.args.is_empty() {
            return Err(Error::InvalidRequest("profile args cannot be empty".into()));
        }
        let saved = self.store.upsert_profile(profile)?;
        if self.manager.is_running() {
            if let Err(error) = self.restart() {
                tracing::warn!(%error, "zapret: failed to restart after saving custom profile");
            }
        }
        Ok(saved)
    }

    pub fn delete_custom_profile(&self, id: &str) -> Result<()> {
        if id == self.active_profile_id()
            || self
                .app_overrides
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .any(|ov| ov.profile_id == id)
        {
            return Err(Error::InvalidRequest("strategy is in use".into()));
        }
        self.store.delete_profile(id)?;
        if self.manager.is_running() {
            if let Err(error) = self.restart() {
                tracing::warn!(%error, "zapret: failed to restart after deleting custom profile");
            }
        }
        Ok(())
    }

    pub fn download_and_install(&self, flavor: ZapretFlavor) -> Result<String> {
        let _install = self.install_lock.lock().unwrap_or_else(|e| e.into_inner());
        let uses_download = |engine| {
            engine == flavor
                || (engine == ZapretFlavor::Flowseal && flavor == ZapretFlavor::Zapret2)
        };
        let was_running = self.manager.is_running() && {
            let active = self.manager.active_slots();
            self.list_profiles().iter().any(|p| {
                uses_download(p.flavor) && active.iter().any(|slot| slot.profile_id == p.id)
            }) || (self.is_enabled() && uses_download(self.flavor()))
        };
        if was_running {
            {
                let mut applied = self.applied_state.lock().unwrap_or_else(|e| e.into_inner());
                self.clear_byedpi_routing();
                self.global_slot_active.store(false, Ordering::Release);
                self.manager.stop();
                *applied = None;
            }
            self.notify_routing_changed();
        }
        let download_res = match flavor {
            ZapretFlavor::Native => Ok("builtin".to_string()),
            ZapretFlavor::ByeDpi => download_byedpi(&self.bin_dir, &self.data_dir),
            ZapretFlavor::Zapret2 => download_zapret2(&self.bin_dir, &self.data_dir),
            ZapretFlavor::Flowseal => download_flowseal(&self.bin_dir, &self.data_dir),
        };
        let tag = match download_res {
            Ok(tag) => tag,
            Err(err) => {
                if was_running {
                    if let Err(error) = self.restart() {
                        tracing::warn!(%error, "zapret: failed to restore running state after download failure");
                    }
                }
                return Err(err);
            }
        };
        if let Ok(mut cache) = self.update_cache.lock() {
            *cache = None;
        }
        if was_running {
            self.restart()?;
        }
        Ok(tag)
    }

    pub fn check_updates(&self, force: bool) -> Value {
        if !force {
            if let Ok(cache) = self.update_cache.lock() {
                if let Some((ts, val)) = cache.as_ref() {
                    if now_unix().saturating_sub(*ts) < 600 {
                        return val.clone();
                    }
                }
            }
        }
        let val = compute_zapret_updates(&self.bin_dir, &self.data_dir);
        if let Ok(mut cache) = self.update_cache.lock() {
            *cache = Some((now_unix(), val.clone()));
        }
        val
    }

    /// Automatically checks and installs updates every 6 hours when `zapret/autoUpdate` is enabled.
    pub fn maybe_auto_update(&self) {
        if !self.auto_update_enabled() {
            return;
        }
        let stamp_path = self.data_dir.join("zapret/.auto_update_checked_at");
        let last = std::fs::read_to_string(&stamp_path)
            .ok()
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(0);
        if now_unix().saturating_sub(last) < 6 * 3600 {
            return;
        }

        let updates = self.check_updates(true);
        let bd_ok = updates.pointer("/byedpi/status").and_then(Value::as_str) != Some("error");
        let z2_ok = updates.pointer("/zapret2/status").and_then(Value::as_str) != Some("error");
        let fs_ok = updates.pointer("/flowseal/status").and_then(Value::as_str) != Some("error");
        if bd_ok || z2_ok || fs_ok {
            let _ = std::fs::create_dir_all(self.data_dir.join("zapret"));
            let _ = std::fs::write(&stamp_path, now_unix().to_string().as_bytes());
        }
        if updates
            .pointer("/byedpi/updateAvailable")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            if let Err(err) = self.download_and_install(ZapretFlavor::ByeDpi) {
                tracing::warn!(%err, "zapret: byedpi auto-update failed");
            }
        }
        if updates
            .pointer("/zapret2/updateAvailable")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            if let Err(err) = self.download_and_install(ZapretFlavor::Zapret2) {
                tracing::warn!(%err, "zapret: zapret2 auto-update failed");
            }
        }
        if updates
            .pointer("/flowseal/updateAvailable")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            if let Err(err) = self.download_and_install(ZapretFlavor::Flowseal) {
                tracing::warn!(%err, "zapret: flowseal auto-update failed");
            }
        }
    }

    pub fn status(&self) -> ZapretStatus {
        let (exited, dead_slots) = self.manager.poll_health_with_dead_slots();
        if !exited.is_empty() {
            *self.applied_state.lock().unwrap_or_else(|e| e.into_inner()) = None;
            if !self.manager.is_running() || dead_slots.contains(&0) {
                self.global_slot_active.store(false, Ordering::Release);
            }
            if !dead_slots.is_empty() {
                if let Ok(mut app_slots) = self.app_slots.write() {
                    for slot_opt in app_slots.values_mut() {
                        if let Some(s) = *slot_opt {
                            if dead_slots.contains(&s) {
                                *slot_opt = None;
                            }
                        }
                    }
                }
                let (remaining_ports, has_routes) =
                    if let Ok(mut routes) = self.byedpi_routes.write() {
                        for ds in &dead_slots {
                            routes.remove(ds);
                        }
                        let ports: HashSet<u16> = routes.values().map(|r| r.port).collect();
                        (ports, !routes.is_empty())
                    } else {
                        (HashSet::new(), false)
                    };
                if let Ok(mut ports) = self.byedpi_ports.write() {
                    *ports = remaining_ports;
                }
                self.byedpi_active.store(has_routes, Ordering::Release);
            }
            if !self.manager.is_running() {
                self.clear_byedpi_routing();
            }
            self.notify_routing_changed();
            let autotune_running = self
                .autotune
                .status
                .lock()
                .map(|st| st.running)
                .unwrap_or(false);
            if !self.manager.is_running() && !autotune_running {
                self.resume_windows_firewall();
            }
        }
        let flavor = self
            .applied_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|state| state.flavor)
            .unwrap_or_else(|| self.flavor());
        let active_slots = self.manager.active_slots();
        let global = self
            .global_slot_active
            .load(Ordering::Acquire)
            .then(|| active_slots.iter().find(|s| s.slot == 0))
            .flatten();
        let configured = self.active_profile_id();
        let (active_id, active_name) = if let Some(slot) = global {
            (slot.profile_id.clone(), slot.profile_name.clone())
        } else if !self.manager.is_running() {
            self.list_profiles()
                .into_iter()
                .find(|p| p.id == configured && p.flavor == flavor)
                .map(|p| (p.id, p.name))
                .unwrap_or_default()
        } else {
            Default::default()
        };
        let paused = self.firewall_paused.load(Ordering::SeqCst);
        let watchdog_enabled = self.watchdog_enabled();
        let wd = self
            .watchdog
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let watchdog_status = if !watchdog_enabled {
            "disabled".to_string()
        } else if wd.status == "disabled" {
            "idle".to_string()
        } else {
            wd.status
        };
        ZapretStatus {
            enabled: self.is_enabled(),
            running: self.manager.is_running(),
            flavor: flavor.as_str().to_string(),
            active_profile_id: active_id,
            active_profile_name: active_name,
            native_available: true,
            byedpi_installed: byedpi_binary_path(&self.bin_dir).is_some(),
            byedpi_version: installed_tag(&self.data_dir, ZapretFlavor::ByeDpi),
            zapret2_installed: zapret2_binary_path(&self.bin_dir).is_some(),
            zapret2_version: installed_tag(&self.data_dir, ZapretFlavor::Zapret2),
            flowseal_installed: self.data_dir.join("zapret/.flowseal_meta.json").is_file(),
            flowseal_version: installed_tag(&self.data_dir, ZapretFlavor::Flowseal),
            windows: cfg!(windows),
            supports_flowseal: cfg!(any(windows, target_os = "linux")),
            uses_windivert: flavor.uses_windivert(),
            per_app_isolation: if flavor == ZapretFlavor::Native {
                "native-proxy".to_string()
            } else if flavor == ZapretFlavor::ByeDpi {
                "byedpi-proxy".to_string()
            } else if cfg!(target_os = "linux") {
                "nfqueue".to_string()
            } else if cfg!(windows) && self.manager.supports_applist(flavor) {
                "winws2-applist".to_string()
            } else {
                "global-only".to_string()
            },
            pids: self.manager.pids(),
            active_slots,
            windows_firewall_active: !flavor.uses_local_proxy() && self.firewall_is_running(),
            windows_mode: if paused {
                "zapret".to_string()
            } else {
                "portmaster".to_string()
            },
            firewall_paused_by_zapret: paused,
            watchdog_enabled,
            watchdog_status,
            watchdog_last_check: wd.last_check,
            watchdog_last_switch: wd.last_switch,
            watchdog_failures: wd.consecutive_failures,
            error: self.manager.last_error(),
        }
    }

    pub fn watchdog_enabled(&self) -> bool {
        self.config.get_as_bool(CFG_ZAPRET_WATCHDOG, false)()
    }

    pub fn set_watchdog_enabled(&self, enabled: bool) -> Result<()> {
        self.config
            .set_config_option(CFG_ZAPRET_WATCHDOG, Value::Bool(enabled))
            .map_err(|e| Error::Config(e.to_string()))?;
        let mut wd = self.watchdog.lock().unwrap_or_else(|e| e.into_inner());
        wd.consecutive_failures = 0;
        wd.tried_ids.clear();
        wd.status = if enabled {
            "idle".to_string()
        } else {
            "disabled".to_string()
        };
        Ok(())
    }

    pub fn active_byedpi_proxy_port(&self) -> Option<u16> {
        if !self.byedpi_active.load(Ordering::Acquire) {
            return None;
        }
        let routes = self.byedpi_routes.read().ok()?;
        if !self.global_slot_active.load(Ordering::Acquire) {
            return None;
        }
        routes.get(&0).map(|r| r.port)
    }

    pub fn probe_live_health(&self) -> autotune::LiveHealthReport {
        self.probe_active_strategy(true, true).unwrap_or_else(|| {
            autotune::LiveHealthReport::unavailable("global strategy route unavailable".into())
        })
    }

    fn probe_active_strategy(&self, yt: bool, dc: bool) -> Option<autotune::LiveHealthReport> {
        if !self.manager.is_running() || !self.global_slot_active.load(Ordering::Acquire) {
            return None;
        }
        let slot = self
            .manager
            .active_slots()
            .into_iter()
            .find(|s| s.slot == 0)?;
        let profile = self
            .list_profiles()
            .into_iter()
            .find(|p| p.id == slot.profile_id)?;
        let port = if profile.flavor.uses_local_proxy() {
            Some(self.active_byedpi_proxy_port()?)
        } else {
            None
        };
        let state = self.current_desired_state(true);
        let covered = |host| {
            autotune::covers(
                &profile,
                host,
                &state.custom_hostlist,
                &state.exclude_hostlist,
            )
        };
        let mut report = autotune::probe_live_health(
            port,
            yt && covered(autotune::YOUTUBE),
            dc && covered(autotune::DISCORD),
        )?;
        if yt && !covered(autotune::YOUTUBE) {
            report.youtube_error = Some("outside profile scope".into());
        }
        if dc && !covered(autotune::DISCORD) {
            report.discord_error = Some("outside profile scope".into());
        }
        Some(report)
    }

    pub fn probe_external_ip(&self) -> Option<String> {
        autotune::probe_external_ip(None)
    }

    pub fn pick_next_watchdog_candidate(
        &self,
        tried: &HashSet<String>,
    ) -> Option<(String, String)> {
        let flavor = self.flavor();
        let active_id = self.active_profile_id();
        let (tuned, targets) = {
            let st = self
                .autotune
                .status
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if st.running || st.targets.iter().any(|s| s == "voice") {
                return None;
            }
            (st.results.clone(), st.targets.clone())
        };
        let want_yt = targets.is_empty() || targets.iter().any(|t| t == "youtube");
        let want_dc = targets.is_empty() || targets.iter().any(|t| t == "discord");
        for cand in tuned {
            if cand.meets_targets(want_yt, want_dc)
                && cand.flavor == flavor.as_str()
                && cand.profile_id != active_id
                && !tried.contains(&cand.profile_id)
            {
                return Some((cand.profile_id, cand.name));
            }
        }
        // Fall back to persisted check results so Watchdog still works after a restart.
        let checks = self.store.list_checks().unwrap_or_default();
        let mut persisted: Vec<StrategyCheckResult> = checks
            .into_values()
            .filter(|c| {
                c.meets_targets(want_yt, want_dc)
                    && c.flavor == flavor.as_str()
                    && c.profile_id != active_id
                    && !tried.contains(&c.profile_id)
            })
            .collect();
        persisted.sort_by_key(|c| std::cmp::Reverse(c.score));
        let profiles = self.list_profiles();
        for chk in persisted {
            if let Some(p) = profiles.iter().find(|p| p.id == chk.profile_id) {
                return Some((p.id.clone(), p.name.clone()));
            }
        }
        None
    }

    /// Runs a single DPI reachability check; switches to the next working
    /// strategy when failures persist (returns a user notification on switch).
    pub fn run_watchdog_tick(&self, force: bool) -> Option<String> {
        if !self.manager.is_running() {
            return None;
        }
        if self
            .deferred_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
        {
            return None;
        }
        if !force && !self.watchdog_enabled() {
            return None;
        }
        let (yt, dc) = {
            let st = self
                .autotune
                .status
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if st.running {
                return None;
            }
            if st.flavor == "all" || st.flavor == self.flavor().as_str() {
                (
                    st.targets.iter().any(|s| s == "youtube"),
                    st.targets.iter().any(|s| s == "discord"),
                )
            } else {
                (true, true)
            }
        };

        let Some(health) = self.probe_active_strategy(yt, dc) else {
            let mut wd = self.watchdog.lock().unwrap_or_else(|e| e.into_inner());
            wd.last_check = now_unix();
            wd.status = "unavailable".to_string();
            return None;
        };
        let now = now_unix();
        let healthy = health.meets(yt, dc);

        if !healthy && !autotune::check_internet_online() {
            let mut wd = self.watchdog.lock().unwrap_or_else(|e| e.into_inner());
            wd.last_check = now;
            wd.status = "offline".to_string();
            return None;
        }

        let switch_target = {
            let mut wd = self.watchdog.lock().unwrap_or_else(|e| e.into_inner());
            wd.last_check = now;
            if healthy {
                wd.consecutive_failures = 0;
                wd.status = "healthy".to_string();
                return None;
            }
            wd.consecutive_failures = wd.consecutive_failures.saturating_add(1);
            wd.status = "degraded".to_string();
            if wd.consecutive_failures < 2 && !force {
                return None;
            }
            let current_id = self.active_profile_id();
            wd.tried_ids.insert(current_id);
            let next = self.pick_next_watchdog_candidate(&wd.tried_ids);
            if next.is_none() {
                wd.tried_ids.clear();
                let current_id = self.active_profile_id();
                wd.tried_ids.insert(current_id);
                self.pick_next_watchdog_candidate(&wd.tried_ids)
            } else {
                next
            }
        };

        let (next_id, next_name) = switch_target?;
        let flavor = self.flavor();
        self.watchdog
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .tried_ids
            .insert(next_id.clone());
        match self.apply_tested(&next_id, flavor, yt, dc, None) {
            Ok(()) => {
                let mut wd = self.watchdog.lock().unwrap_or_else(|e| e.into_inner());
                wd.consecutive_failures = 0;
                wd.status = "switched".to_string();
                wd.last_switch = Some(next_name.clone());
                Some(format!(
                    "DPI watchdog switched strategy to {next_name} ({next_id})"
                ))
            }
            Err(error) => {
                tracing::warn!(%error, next_id, "zapret watchdog: failed to switch strategy");
                None
            }
        }
    }
}

/// Ensures a ByeDPI TCP strategy also contains a dedicated userspace UDP fake
/// group for Discord voice/STUN and QUIC traffic.
pub(crate) fn ensure_byedpi_discord_udp_group(args: &mut Vec<String>) {
    let has_udp_group = args.windows(2).any(|w| {
        (w[0] == "-K" || w[0] == "--proto")
            && w[1]
                .split(',')
                .any(|p| p.trim().eq_ignore_ascii_case("u") || p.trim().eq_ignore_ascii_case("udp"))
    }) || args
        .iter()
        .any(|a| a == "-Ku" || a == "--proto=u" || a == "--proto=udp");
    if has_udp_group {
        return;
    }
    let mut insert_at = 0usize;
    while insert_at < args.len() {
        let tok = &args[insert_at];
        if crate::manager::byedpi_is_global_value_flag(tok) {
            insert_at = (insert_at + 2).min(args.len());
        } else if crate::manager::byedpi_is_global_eq_or_bool_flag(tok) {
            insert_at += 1;
        } else {
            break;
        }
    }
    let udp_prefix = [
        "-K".to_string(),
        "u".to_string(),
        "-a".to_string(),
        "6".to_string(),
        "-t".to_string(),
        "8".to_string(),
        "-l".to_string(),
        "{DISCORD_UDP_FAKE}".to_string(),
        "-A".to_string(),
        "none".to_string(),
    ];
    args.splice(insert_at..insert_at, udp_prefix);
}

fn merge_process_names(target: &mut Vec<String>, source: &[String]) {
    for raw in source {
        let norm = raw.trim().to_ascii_lowercase();
        if !norm.is_empty() && !target.contains(&norm) {
            target.push(norm);
        }
    }
    target.sort();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn invalid_ids_do_not_fall_back_or_enable_a_different_profile() {
        let data = std::env::temp_dir().join(format!("pm-selection-{}", std::process::id()));
        std::fs::create_dir_all(&data).unwrap();
        let cfg = Arc::new(Config::new());
        register_options(&cfg).unwrap();
        let dbs = Arc::new(Databases::new(&data).unwrap());
        cfg.register_database(&dbs).unwrap();
        let z = Zapret::new(&cfg, &dbs, data.clone(), data.join("bin"), Arc::default());
        let mut bad = z.current_desired_state(true);
        bad.active_profile_id = "missing".into();
        assert!(matches!(z.plan(&bad), Err(Error::ProfileNotFound(_))));
        bad.active_profile_id = default_profile_id_str().into();
        bad.app_overrides.push(AppZapretOverride {
            app_id: "a".into(),
            mode: "enabled".into(),
            profile_id: "missing".into(),
            custom_args: String::new(),
            process_names: vec![],
        });
        assert!(matches!(z.plan(&bad), Err(Error::ProfileNotFound(_))));
        let mut duplicate = builtin_byedpi_profiles().remove(0);
        duplicate.id = "zapret2-youtube-only".into();
        assert!(z.save_custom_profile(duplicate).is_err());
        assert!(z.select_profile("byedpi-discord-only", None, true).is_err());
        assert_eq!(z.active_profile_id(), default_profile_id_str());
        assert!(!z.is_enabled());
        assert!(!z.probe_live_health().youtube_ok);
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn computes_per_app_slots_and_disables() {
        let temp = std::env::temp_dir().join(format!("pm-zapret-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let data_dir = temp.join("data");
        let bin_dir = temp.join("bin");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&bin_dir).unwrap();

        let cfg = Arc::new(Config::new());
        register_options(&cfg).unwrap();
        let dbs = Arc::new(Databases::new(&data_dir).unwrap());
        cfg.register_database(&dbs).unwrap();
        let cfg_path = data_dir.join("config.json");
        std::fs::write(&cfg_path, "{}").unwrap();
        cfg.start(&cfg_path).unwrap();

        let z = Zapret::new(
            &cfg,
            &dbs,
            data_dir,
            bin_dir,
            Arc::new(RwLock::new(HashSet::new())),
        );
        z.sync_app_overrides(vec![
            AppZapretOverride {
                app_id: "local/discord".into(),
                mode: "enabled".into(),
                profile_id: "zapret2-discord-only".into(),
                custom_args: String::new(),
                process_names: vec!["Discord.exe".into()],
            },
            AppZapretOverride {
                app_id: "local/bank".into(),
                mode: "disabled".into(),
                profile_id: String::new(),
                custom_args: String::new(),
                process_names: vec!["BankApp.exe".into()],
            },
        ]);

        let (specs, map, disabled_procs) = z.compute_slot_plan(ZapretFlavor::Zapret2);
        assert_eq!(specs.len(), 2);
        assert_eq!(specs[0].slot, 0);
        assert!(specs[0].is_global);
        assert_eq!(specs[1].slot, 1);
        assert!(!specs[1].is_global);
        assert_eq!(specs[1].profile.id, "zapret2-discord-only");
        assert_eq!(specs[1].process_names, vec!["discord.exe".to_string()]);
        assert_eq!(disabled_procs, vec!["bankapp.exe".to_string()]);
        assert_eq!(map.get("local/discord"), Some(&Some(1)));
        assert_eq!(map.get("local/bank"), Some(&None));

        let (app_only_specs, app_only_map, app_only_disabled) =
            z.compute_slot_plan_for(ZapretFlavor::Zapret2, false);
        assert_eq!(app_only_specs.len(), 1);
        assert_eq!(app_only_specs[0].slot, 0);
        assert!(!app_only_specs[0].is_global);
        assert_eq!(app_only_specs[0].profile.id, "zapret2-discord-only");
        assert_eq!(
            app_only_specs[0].process_names,
            vec!["discord.exe".to_string()]
        );
        assert_eq!(app_only_disabled, vec!["bankapp.exe".to_string()]);
        assert_eq!(app_only_map.get("local/discord"), Some(&Some(0)));
        assert_eq!(app_only_map.get("local/bank"), Some(&None));
        assert_eq!(app_only_map.get("local/unlisted"), None);
        assert!(z.has_enabled_app_overrides());
        assert_eq!(z.should_run(), cfg!(target_os = "linux"));

        let api = pm_api::Api::new("127.0.0.1:0");
        z.register_api(&api).unwrap();
        assert!(api.endpoint("zapret/status").is_some());
        assert!(api.endpoint("zapret/autotune/start").is_some());

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn profile_item_endpoint_accepts_both_put_and_delete() {
        let temp =
            std::env::temp_dir().join(format!("pm-zapret-profile-api-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let data_dir = temp.join("data");
        let bin_dir = temp.join("bin");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&bin_dir).unwrap();

        let cfg = Arc::new(Config::new());
        register_options(&cfg).unwrap();
        let dbs = Arc::new(Databases::new(&data_dir).unwrap());
        cfg.register_database(&dbs).unwrap();

        let z = Zapret::new(
            &cfg,
            &dbs,
            data_dir,
            bin_dir,
            Arc::new(RwLock::new(HashSet::new())),
        );
        let api = pm_api::Api::new("127.0.0.1:0");
        api.set_dev_mode(true);
        z.register_api(&api).unwrap();

        let body = serde_json::to_vec(&serde_json::json!({
            "id": "custom-test",
            "name": "Custom Test",
            "flavor": "zapret2",
            "args": ["--dpi-desync=fake"],
        }))
        .unwrap();
        let put_req = pm_api::Request::new("PUT", "/api/v1/zapret/profiles/custom-test")
            .with_host("127.0.0.1:817")
            .with_body(body);
        let put_resp = api.handle(put_req);
        assert_eq!(put_resp.status, 200, "{}", put_resp.body_string());

        let del_req = pm_api::Request::new("DELETE", "/api/v1/zapret/profiles/custom-test")
            .with_host("127.0.0.1:817");
        let del_resp = api.handle(del_req);
        assert_eq!(del_resp.status, 200, "{}", del_resp.body_string());

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn explicit_per_app_override_is_isolated_from_global_slot_zero() {
        let temp =
            std::env::temp_dir().join(format!("pm-zapret-slot-isolation-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let data_dir = temp.join("data");
        let bin_dir = temp.join("bin");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&bin_dir).unwrap();

        let cfg = Arc::new(Config::new());
        register_options(&cfg).unwrap();
        let dbs = Arc::new(Databases::new(&data_dir).unwrap());
        cfg.register_database(&dbs).unwrap();
        let cfg_path = data_dir.join("config.json");
        std::fs::write(&cfg_path, "{}").unwrap();
        cfg.start(&cfg_path).unwrap();
        cfg.set_config_option(
            CFG_ZAPRET_ACTIVE_PROFILE,
            Value::String("zapret2-discord-only".into()),
        )
        .unwrap();

        let z = Zapret::new(
            &cfg,
            &dbs,
            data_dir,
            bin_dir,
            Arc::new(RwLock::new(HashSet::new())),
        );
        z.sync_app_overrides(vec![
            AppZapretOverride {
                app_id: "local/vesktop".into(),
                mode: "enabled".into(),
                profile_id: "zapret2-discord-only".into(),
                custom_args: String::new(),
                process_names: vec!["vesktop.exe".into()],
            },
            AppZapretOverride {
                app_id: "local/discord".into(),
                mode: "enabled".into(),
                profile_id: "zapret2-discord-only".into(),
                custom_args: String::new(),
                process_names: vec!["Discord.exe".into()],
            },
            AppZapretOverride {
                app_id: "local/other".into(),
                mode: "enabled".into(),
                profile_id: String::new(),
                custom_args: String::new(),
                process_names: vec!["other.exe".into()],
            },
        ]);

        let (specs, map, _) = z.compute_slot_plan(ZapretFlavor::Zapret2);
        assert_eq!(specs.len(), 2);
        assert_eq!(specs[0].slot, 0);
        assert_eq!(specs[0].profile.id, "zapret2-discord-only");
        assert_eq!(specs[1].slot, 1);
        assert_eq!(specs[1].profile.id, "zapret2-discord-only");
        assert_eq!(
            specs[1].process_names,
            vec!["discord.exe".to_string(), "vesktop.exe".to_string()]
        );
        assert_eq!(map.get("local/other"), Some(&Some(0)));
        assert_eq!(map.get("local/discord"), Some(&Some(1)));
        assert_eq!(map.get("local/vesktop"), Some(&Some(1)));

        // Switching global profile must not alter Vesktop's dedicated slot.
        cfg.set_config_option(
            CFG_ZAPRET_ACTIVE_PROFILE,
            Value::String("zapret2-pure-disorder".into()),
        )
        .unwrap();
        let (specs_after, map_after, _) = z.compute_slot_plan(ZapretFlavor::Zapret2);
        assert_eq!(specs_after.len(), 2);
        assert_eq!(specs_after[0].profile.id, "zapret2-pure-disorder");
        assert_eq!(specs_after[1].profile.id, "zapret2-discord-only");
        assert_eq!(map_after.get("local/other"), Some(&Some(0)));
        assert_eq!(map_after.get("local/vesktop"), Some(&Some(1)));

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn linux_routes_mixed_engines_per_app_without_global_fallback() {
        let data = std::env::temp_dir().join(format!("pm-mixed-slots-{}", std::process::id()));
        std::fs::create_dir_all(&data).unwrap();
        let cfg = Arc::new(Config::new());
        register_options(&cfg).unwrap();
        let dbs = Arc::new(Databases::new(&data).unwrap());
        cfg.register_database(&dbs).unwrap();
        let z = Zapret::new(&cfg, &dbs, data.clone(), data.join("bin"), Arc::default());
        let mut state = z.current_desired_state(true);
        state.flavor = ZapretFlavor::Zapret2;
        state.active_profile_id = builtin_zapret2_profiles()[0].id.clone();
        let mut flow = builtin_zapret2_profiles().remove(0);
        flow.id = "custom-flow".into();
        flow.builtin = false;
        flow.flavor = ZapretFlavor::Flowseal;
        z.store.upsert_profile(flow).unwrap();
        for (app, profile) in [("voice", "byedpi-discord-only"), ("browser", "custom-flow")] {
            state.app_overrides.push(AppZapretOverride {
                app_id: app.into(),
                mode: "enabled".into(),
                profile_id: profile.into(),
                custom_args: String::new(),
                process_names: vec![],
            });
        }
        let (specs, map, _) = z.plan(&state).unwrap();
        assert_eq!(
            specs.iter().map(|s| s.profile.flavor).collect::<Vec<_>>(),
            [
                ZapretFlavor::Zapret2,
                ZapretFlavor::ByeDpi,
                ZapretFlavor::Flowseal
            ]
        );
        *z.app_slots.write().unwrap() = map;
        z.manager.set_running_for_test(true);
        z.byedpi_routes.write().unwrap().insert(
            1,
            ByeDpiSlotRoute {
                port: 10811,
                tcp_ports: vec![(443, 443)],
                udp_ports: vec![(19294, 19344)],
            },
        );
        z.byedpi_active.store(true, Ordering::Release);
        z.global_slot_active.store(true, Ordering::Release);
        assert_eq!(z.slot_for_app("browser"), Some(2));
        assert_eq!(z.slot_for_app("voice"), None);
        assert_eq!(z.slot_for_app("other"), Some(0));
        assert!(z
            .byedpi_proxy_for_connection("voice", 17, 19296, "")
            .is_some());
        assert!(z
            .byedpi_proxy_for_connection("browser", 6, 443, "")
            .is_none());
        state.include_global = false;
        assert_eq!(z.plan(&state).unwrap().0.len(), 2);
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn slot_plan_order_is_deterministic_across_override_orders() {
        let temp =
            std::env::temp_dir().join(format!("pm-zapret-slot-order-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let data_dir = temp.join("data");
        let bin_dir = temp.join("bin");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&bin_dir).unwrap();

        let cfg = Arc::new(Config::new());
        register_options(&cfg).unwrap();
        let dbs = Arc::new(Databases::new(&data_dir).unwrap());
        cfg.register_database(&dbs).unwrap();
        let cfg_path = data_dir.join("config.json");
        std::fs::write(&cfg_path, "{}").unwrap();
        cfg.start(&cfg_path).unwrap();

        let z = Zapret::new(
            &cfg,
            &dbs,
            data_dir,
            bin_dir,
            Arc::new(RwLock::new(HashSet::new())),
        );
        let a = AppZapretOverride {
            app_id: "local/app-a".into(),
            mode: "enabled".into(),
            profile_id: "zapret2-youtube-only".into(),
            custom_args: String::new(),
            process_names: vec!["appa.exe".into()],
        };
        let b = AppZapretOverride {
            app_id: "local/app-b".into(),
            mode: "enabled".into(),
            profile_id: "zapret2-discord-only".into(),
            custom_args: String::new(),
            process_names: vec!["appb.exe".into()],
        };

        z.sync_app_overrides(vec![b.clone(), a.clone()]);
        let (_, map1, _) = z.compute_slot_plan(ZapretFlavor::Zapret2);
        z.sync_app_overrides(vec![a, b.clone()]);
        let (_, map2, _) = z.compute_slot_plan(ZapretFlavor::Zapret2);
        assert_eq!(map1, map2);
        assert_eq!(map1.get("local/app-a"), Some(&Some(1)));
        assert_eq!(map1.get("local/app-b"), Some(&Some(2)));
        let mut old = z.current_desired_state(true);
        old.flavor = ZapretFlavor::Zapret2;
        let mut new = old.clone();
        new.app_overrides = vec![b];
        let (mut specs, mut next, _) = z.plan(&new).unwrap();
        preserve_slots(&old, &map1, &new, &mut specs, &mut next);
        assert_eq!(next["local/app-b"], Some(2));
        assert_eq!(specs[1].slot, 2);
        assert_eq!(specs[0].slot, 0);

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn routing_changed_callback_fires_on_stop() {
        use std::sync::atomic::AtomicUsize;

        let temp = std::env::temp_dir().join(format!("pm-zapret-callback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let data_dir = temp.join("data");
        let bin_dir = temp.join("bin");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&bin_dir).unwrap();

        let cfg = Arc::new(Config::new());
        register_options(&cfg).unwrap();
        let dbs = Arc::new(Databases::new(&data_dir).unwrap());
        cfg.register_database(&dbs).unwrap();
        let cfg_path = data_dir.join("config.json");
        std::fs::write(&cfg_path, "{}").unwrap();
        cfg.start(&cfg_path).unwrap();

        let z = Zapret::new(
            &cfg,
            &dbs,
            data_dir,
            bin_dir,
            Arc::new(RwLock::new(HashSet::new())),
        );
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_cb = Arc::clone(&hits);
        z.set_on_routing_changed(Arc::new(move || {
            hits_cb.fetch_add(1, Ordering::Relaxed);
        }));

        z.stop();
        assert_eq!(hits.load(Ordering::Relaxed), 1);

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn select_profile_supports_native_flowseal() {
        let temp =
            std::env::temp_dir().join(format!("pm-zapret-flowseal-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let data_dir = temp.join("data");
        let bin_dir = temp.join("bin");
        let fs_dir = data_dir.join("zapret").join("flowseal");
        std::fs::create_dir_all(&fs_dir).unwrap();
        std::fs::create_dir_all(&bin_dir).unwrap();
        std::fs::write(
            fs_dir.join("general.bat"),
            "@echo off\r\nstart \"zapret\" winws2.exe --wf-tcp-out=80,443 --filter-tcp=443 --lua-desync=fake\r\n",
        )
        .unwrap();

        let cfg = Arc::new(Config::new());
        register_options(&cfg).unwrap();
        let dbs = Arc::new(Databases::new(&data_dir).unwrap());
        cfg.register_database(&dbs).unwrap();

        let z = Zapret::new(
            &cfg,
            &dbs,
            data_dir,
            bin_dir,
            Arc::new(RwLock::new(HashSet::new())),
        );
        let res = z.select_profile("flowseal-general", Some(ZapretFlavor::Flowseal), false);
        res.unwrap();
        assert_eq!(z.flavor(), ZapretFlavor::Flowseal);
        assert_eq!(z.active_profile_id(), "flowseal-general");
        assert!(z.status().supports_flowseal);

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn windows_applist_slot_plan_collects_disabled_and_per_app_exe_names() {
        let temp = std::env::temp_dir().join(format!("pm-zapret-win-plan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let data_dir = temp.join("data");
        let bin_dir = temp.join("bin");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&bin_dir).unwrap();

        let cfg = Arc::new(Config::new());
        register_options(&cfg).unwrap();
        let dbs = Arc::new(Databases::new(&data_dir).unwrap());
        cfg.register_database(&dbs).unwrap();
        let cfg_path = data_dir.join("config.json");
        std::fs::write(&cfg_path, "{}").unwrap();
        cfg.start(&cfg_path).unwrap();

        let z = Zapret::new(
            &cfg,
            &dbs,
            data_dir,
            bin_dir,
            Arc::new(RwLock::new(HashSet::new())),
        );
        z.sync_app_overrides(vec![
            AppZapretOverride {
                app_id: "local/chrome".into(),
                mode: "disabled".into(),
                profile_id: String::new(),
                custom_args: String::new(),
                process_names: vec!["Chrome.exe".into(), "chrome.exe".into()],
            },
            AppZapretOverride {
                app_id: "local/discord".into(),
                mode: "enabled".into(),
                profile_id: "zapret2-discord-only".into(),
                custom_args: String::new(),
                process_names: vec!["Discord.exe".into()],
            },
            AppZapretOverride {
                app_id: "local/vesktop".into(),
                mode: "enabled".into(),
                profile_id: "zapret2-discord-only".into(),
                custom_args: String::new(),
                process_names: vec!["Vesktop.exe".into()],
            },
        ]);

        let (specs_with_global, _, disabled_with_global) =
            z.compute_slot_plan(ZapretFlavor::Zapret2);
        assert_eq!(specs_with_global.len(), 2);
        assert!(specs_with_global[0].is_global);
        assert!(specs_with_global[0].process_names.is_empty());
        assert!(!specs_with_global[1].is_global);
        assert_eq!(
            specs_with_global[1].process_names,
            vec!["discord.exe".to_string(), "vesktop.exe".to_string()]
        );
        assert_eq!(disabled_with_global, vec!["chrome.exe".to_string()]);

        let (specs_app_only, _, disabled_app_only) =
            z.compute_slot_plan_for(ZapretFlavor::Zapret2, false);
        assert_eq!(specs_app_only.len(), 1);
        assert!(!specs_app_only[0].is_global);
        assert_eq!(
            specs_app_only[0].process_names,
            vec!["discord.exe".to_string(), "vesktop.exe".to_string()]
        );
        assert_eq!(disabled_app_only, vec!["chrome.exe".to_string()]);

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn failed_start_restores_paused_firewall() {
        let temp =
            std::env::temp_dir().join(format!("pm-zapret-fw-rollback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let data_dir = temp.join("data");
        let bin_dir = temp.join("bin");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&bin_dir).unwrap();

        let cfg = Arc::new(Config::new());
        register_options(&cfg).unwrap();
        let dbs = Arc::new(Databases::new(&data_dir).unwrap());
        cfg.register_database(&dbs).unwrap();
        let cfg_path = data_dir.join("config.json");
        std::fs::write(&cfg_path, "{}").unwrap();
        cfg.start(&cfg_path).unwrap();

        let z = Zapret::new(
            &cfg,
            &dbs,
            data_dir,
            bin_dir,
            Arc::new(RwLock::new(HashSet::new())),
        );
        let active = Arc::new(AtomicBool::new(true));
        let stops = Arc::new(AtomicUsize::new(0));
        let starts = Arc::new(AtomicUsize::new(0));

        let active_run = Arc::clone(&active);
        let active_stop = Arc::clone(&active);
        let stops_cb = Arc::clone(&stops);
        let active_start = Arc::clone(&active);
        let starts_cb = Arc::clone(&starts);
        z.set_windows_firewall_hooks(
            Arc::new(move || active_run.load(Ordering::SeqCst)),
            Arc::new(move || {
                stops_cb.fetch_add(1, Ordering::SeqCst);
                active_stop.store(false, Ordering::SeqCst);
            }),
            Arc::new(move || {
                starts_cb.fetch_add(1, Ordering::SeqCst);
                active_start.store(true, Ordering::SeqCst);
                Ok(())
            }),
        );

        assert!(z.start().is_err());
        assert_eq!(stops.load(Ordering::SeqCst), 1);
        assert_eq!(starts.load(Ordering::SeqCst), 1);
        assert!(active.load(Ordering::SeqCst));
        assert!(!z.firewall_paused.load(Ordering::SeqCst));
        assert!(z.status().windows_firewall_active);

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn byedpi_flavor_never_pauses_firewall_and_routes_per_app() {
        let temp =
            std::env::temp_dir().join(format!("pm-zapret-byedpi-routing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let data_dir = temp.join("data");
        let bin_dir = temp.join("bin");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&bin_dir).unwrap();

        let cfg = Arc::new(Config::new());
        register_options(&cfg).unwrap();
        let dbs = Arc::new(Databases::new(&data_dir).unwrap());
        cfg.register_database(&dbs).unwrap();
        let cfg_path = data_dir.join("config.json");
        std::fs::write(&cfg_path, "{}").unwrap();
        cfg.start(&cfg_path).unwrap();
        cfg.set_config_option(CFG_ZAPRET_FLAVOR, Value::String("byedpi".into()))
            .unwrap();

        assert_eq!(ZapretFlavor::parse("byedpi"), ZapretFlavor::ByeDpi);
        assert_eq!(ZapretFlavor::parse("ciadpi"), ZapretFlavor::ByeDpi);
        assert_eq!(ZapretFlavor::ByeDpi.as_str(), "byedpi");
        assert!(ZapretFlavor::ByeDpi.uses_local_proxy());
        assert!(!ZapretFlavor::ByeDpi.uses_windivert());
        assert!(!ZapretFlavor::Zapret2.uses_local_proxy());

        let z = Zapret::new(
            &cfg,
            &dbs,
            data_dir,
            bin_dir,
            Arc::new(RwLock::new(HashSet::new())),
        );
        let active = Arc::new(AtomicBool::new(true));
        let stops = Arc::new(AtomicUsize::new(0));
        let active_run = Arc::clone(&active);
        let stops_cb = Arc::clone(&stops);
        z.set_windows_firewall_hooks(
            Arc::new(move || active_run.load(Ordering::SeqCst)),
            Arc::new(move || {
                stops_cb.fetch_add(1, Ordering::SeqCst);
            }),
            Arc::new(|| Ok(())),
        );

        // Even when start fails because ciadpi is missing, ByeDPI must not stop the firewall.
        assert!(z.start().is_err());
        assert_eq!(stops.load(Ordering::SeqCst), 0);
        let st = z.status();
        assert!(!st.windows_firewall_active);
        assert_eq!(st.per_app_isolation, "byedpi-proxy");
        assert!(z.supports_per_app_isolation());

        // Populate ByeDPI routing tables and verify per-app, port, and exclude-domain decisions.
        {
            let mut app_slots = z.app_slots.write().unwrap();
            app_slots.insert("app-disabled".into(), None);
            app_slots.insert("app-custom".into(), Some(1));
        }
        z.global_slot_active.store(true, Ordering::Release);
        {
            let mut routes = z.byedpi_routes.write().unwrap();
            routes.insert(
                0,
                ByeDpiSlotRoute {
                    port: 10810,
                    tcp_ports: parse_port_ranges("80,443"),
                    udp_ports: parse_port_ranges("443,50000-50100"),
                },
            );
            routes.insert(
                1,
                ByeDpiSlotRoute {
                    port: 10811,
                    tcp_ports: parse_port_ranges("443"),
                    udp_ports: Vec::new(),
                },
            );
        }
        {
            let mut ports = z.byedpi_ports.write().unwrap();
            ports.insert(10810);
            ports.insert(10811);
        }
        {
            let mut excl = z.byedpi_exclude_hosts.write().unwrap();
            excl.push("bank.example".into());
        }
        z.byedpi_active.store(true, Ordering::Release);
        z.manager.set_running_for_test(true);

        assert!(z.needs_local_proxy());
        assert!(z.is_byedpi_port(10810));
        assert!(z.is_byedpi_port(10811));
        assert!(!z.is_byedpi_port(9999));
        // NFQUEUE slot_for_app must yield while ByeDPI is active.
        assert_eq!(z.slot_for_app("any-app"), None);

        assert_eq!(
            z.byedpi_proxy_for_connection("any-app", 6, 443, "youtube.com"),
            Some("socks5://127.0.0.1:10810".to_string())
        );
        assert_eq!(
            z.byedpi_proxy_for_connection("any-app", 17, 50050, ""),
            Some("socks5://127.0.0.1:10810".to_string())
        );
        assert_eq!(
            z.byedpi_proxy_for_connection("any-app", 6, 22, "example.com"),
            None
        );
        assert_eq!(
            z.byedpi_proxy_for_connection("app-disabled", 6, 443, "youtube.com"),
            None
        );
        assert_eq!(
            z.byedpi_proxy_for_connection("app-custom", 6, 443, "discord.com"),
            Some("socks5://127.0.0.1:10811".to_string())
        );
        assert_eq!(
            z.byedpi_proxy_for_connection("app-custom", 17, 443, "discord.com"),
            None
        );
        // Excluded domain (exact + subdomain) bypasses ByeDPI, unrelated suffix does not.
        assert_eq!(
            z.byedpi_proxy_for_connection("any-app", 6, 443, "bank.example"),
            None
        );
        assert_eq!(
            z.byedpi_proxy_for_connection("any-app", 6, 443, "api.bank.example."),
            None
        );
        assert_eq!(
            z.byedpi_proxy_for_connection("any-app", 6, 443, "notbank.example"),
            Some("socks5://127.0.0.1:10810".to_string())
        );

        z.manager.set_running_for_test(false);
        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn windows_mode_switch_and_discord_udp_helper() {
        let mut args = vec![
            "-T".into(),
            "2".into(),
            "-L".into(),
            "3".into(),
            "-d1".into(),
            "-r1+s".into(),
        ];
        ensure_byedpi_discord_udp_group(&mut args);
        assert_eq!(&args[..4], &["-T", "2", "-L", "3"]);
        assert_eq!(
            &args[4..14],
            &[
                "-K",
                "u",
                "-a",
                "6",
                "-t",
                "8",
                "-l",
                "{DISCORD_UDP_FAKE}",
                "-A",
                "none"
            ]
        );
        assert_eq!(&args[14..], &["-d1", "-r1+s"]);
        // Calling twice is idempotent.
        let prev = args.clone();
        ensure_byedpi_discord_udp_group(&mut args);
        assert_eq!(args, prev);

        let temp = std::env::temp_dir().join(format!("pm-zapret-winmode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let data_dir = temp.join("data");
        let bin_dir = temp.join("bin");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&bin_dir).unwrap();

        let cfg = Arc::new(Config::new());
        register_options(&cfg).unwrap();
        let dbs = Arc::new(Databases::new(&data_dir).unwrap());
        cfg.register_database(&dbs).unwrap();
        let cfg_path = data_dir.join("config.json");
        std::fs::write(&cfg_path, "{}").unwrap();
        cfg.start(&cfg_path).unwrap();

        let z = Zapret::new(
            &cfg,
            &dbs,
            data_dir,
            bin_dir,
            Arc::new(RwLock::new(HashSet::new())),
        );
        let active = Arc::new(AtomicBool::new(true));
        let active_run = Arc::clone(&active);
        let active_stop = Arc::clone(&active);
        let active_start = Arc::clone(&active);
        z.set_windows_firewall_hooks(
            Arc::new(move || active_run.load(Ordering::SeqCst)),
            Arc::new(move || active_stop.store(false, Ordering::SeqCst)),
            Arc::new(move || {
                active_start.store(true, Ordering::SeqCst);
                Ok(())
            }),
        );

        assert!(z.set_windows_mode("invalid").is_err());
        // Switching to "zapret" fails because winws2 isn't installed, and rolls back firewall.
        assert!(z.set_windows_mode("zapret").is_err());
        assert!(active.load(Ordering::SeqCst));
        assert_eq!(z.status().windows_mode, "portmaster");
        assert!(!z.status().firewall_paused_by_zapret);

        // Switching back to "portmaster" succeeds and keeps firewall active.
        let st = z.set_windows_mode("portmaster").unwrap();
        assert_eq!(st.windows_mode, "portmaster");
        assert!(!st.firewall_paused_by_zapret);
        assert!(active.load(Ordering::SeqCst));

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn watchdog_never_switches_to_untested_profiles() {
        let temp = std::env::temp_dir().join(format!(
            "pm-zapret-watchdog-test-{}-{}",
            std::process::id(),
            now_unix()
        ));
        let _ = std::fs::remove_dir_all(&temp);
        let data_dir = temp.join("data");
        let bin_dir = temp.join("bin");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&bin_dir).unwrap();

        let cfg = Arc::new(Config::new());
        register_options(&cfg).unwrap();
        let dbs = Arc::new(Databases::new(&data_dir).unwrap());
        cfg.register_database(&dbs).unwrap();
        let cfg_path = data_dir.join("config.json");
        std::fs::write(&cfg_path, "{}").unwrap();
        cfg.start(&cfg_path).unwrap();

        let z = Zapret::new(
            &cfg,
            &dbs,
            data_dir,
            bin_dir,
            Arc::new(RwLock::new(HashSet::new())),
        );
        assert!(!z.status().watchdog_enabled);
        assert_eq!(z.status().watchdog_status, "disabled");

        z.set_watchdog_enabled(true).unwrap();
        assert!(z.status().watchdog_enabled);
        assert_eq!(z.status().watchdog_status, "idle");

        // No benchmark results, no automatic replacement.
        let mut tried = HashSet::new();
        tried.insert(z.active_profile_id());
        let next = z.pick_next_watchdog_candidate(&tried);
        assert!(next.is_none());

        let _ = std::fs::remove_dir_all(&temp);
    }
}
