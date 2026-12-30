//! Live firewall wiring for the core (A7b-3).
//!
//! Builds the environment the firewall deciders need from the core's modules,
//! creates the connection store and packet handler, and (when the filter is
//! enabled and the process has the required privileges) installs iptables and
//! starts the nfqueue readers. Root-dependent parts are guarded so the core
//! still builds and tests unprivileged.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use pm_config::Config;
use pm_firewall::inspection::InspectorRegistry;
use pm_firewall::packet::{
    AttemptAnalytics, BandwidthMethod, BandwidthSink, BandwidthUpdate, ConntrackControl,
    ExternalVerdict, LayeredProfileLookup, PacketEnv, PacketHandler, QueuedPacket, SystemConntrack,
};

/// Config key enabling Linux cgroup v2 eBPF pre-handshake interception and accounting.
pub const CFG_FILTER_EBPF_PREHANDSHAKE: &str = "filter/ebpfPreHandshake";
#[cfg(target_os = "linux")]
use pm_firewall::packet::NfqPacket;
use pm_firewall::{
    create_prompt, endpoint_rule, CustomLists, FirewallEnv, LocalNetwork, MulticastRequest,
    PromptEnv, PromptProfile, ServiceCustomLists, SplitTunnelEnv, CANCEL_PROMPT,
};
use pm_splittun::{SplitTunnelEnvAdapter, SplitTunnelProfiles};
use pm_netenv::OnlineStatus;
use pm_network::{
    Environment, LocalProfileInfo, Network, ProcessResolver, ProfileLookup, SharedConnection,
    SystemProcessResolver,
};
use pm_process::{
    ProcReader, Process, ProcessCache, SYSTEM_PROCESS_ID, UNIDENTIFIED_PROCESS_ID,
    UNSOLICITED_PROCESS_ID,
};
use pm_profile::{
    create_special_profile, Fingerprint, GlobalProfileConfig, LayeredProfile,
    Profile, ProfileStore, SYSTEM_PROFILE_ID, SYSTEM_RESOLVER_PROFILE_ID,
    UNIDENTIFIED_PROFILE_ID, FINGERPRINT_OPERATION_EQUALS, FINGERPRINT_OPERATION_GLOB,
    FINGERPRINT_TYPE_PATH, FINGERPRINT_TYPE_TAG, PORTMASTER_PROFILE_ID, SOURCE_LOCAL,
};
use pm_resolver::ipinfo::IpInfoStore;
use pm_resolver::ResolverService;
#[cfg(target_os = "linux")]
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// True only when `process.pid` matches the actively tracked Xray child PID.
fn is_active_xray_pid(pid_slot: &AtomicU32, process: &Process) -> bool {
    let pid = pid_slot.load(Ordering::Acquire);
    pid != 0 && process.pid == pid as i32
}

fn is_active_zapret_pid(pids: &RwLock<std::collections::HashSet<u32>>, process: &Process) -> bool {
    process.pid > 0
        && pids
            .read()
            .is_ok_and(|set| set.contains(&(process.pid as u32)))
}

fn extract_exe_basename_raw(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let last = trimmed.rsplit(['\\', '/']).next()?.trim();
    if last.is_empty()
        || last == "."
        || last == ".."
        || last.contains('*')
        || last.contains('?')
    {
        return None;
    }
    Some(last.to_string())
}

fn extract_exe_basename(raw: &str) -> Option<String> {
    extract_exe_basename_raw(raw).map(|s| s.to_lowercase())
}

#[cfg(target_os = "linux")]
fn extract_profile_process_names_exact(profile: &Profile) -> Vec<String> {
    let mut names = Vec::new();
    let mut push_raw = |raw: &str| {
        if let Some(name) = extract_exe_basename_raw(raw) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    };
    push_raw(&profile.presentation_path);
    push_raw(&profile.linked_path);
    for fp in &profile.fingerprints {
        if fp.type_.eq_ignore_ascii_case(FINGERPRINT_TYPE_PATH)
            && (fp.operation.eq_ignore_ascii_case(FINGERPRINT_OPERATION_EQUALS)
                || fp.operation.eq_ignore_ascii_case(FINGERPRINT_OPERATION_GLOB))
        {
            push_raw(&fp.value);
        }
    }
    names
}

fn extract_profile_process_names(profile: &Profile) -> Vec<String> {
    let mut names = Vec::new();
    let mut push_raw = |raw: &str| {
        if let Some(name) = extract_exe_basename(raw) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    };
    push_raw(&profile.presentation_path);
    push_raw(&profile.linked_path);
    for fp in &profile.fingerprints {
        if fp.type_.eq_ignore_ascii_case(FINGERPRINT_TYPE_PATH)
            && (fp.operation.eq_ignore_ascii_case(FINGERPRINT_OPERATION_EQUALS)
                || fp.operation.eq_ignore_ascii_case(FINGERPRINT_OPERATION_GLOB))
        {
            push_raw(&fp.value);
        }
    }
    names.sort();
    names
}

/// Returns the fixed profile ID for special processes, like Go
/// `Process.getSpecialProfileID`. UI/notifier parent-walk detection is not
/// available in the Rust process model, so only PID- and path-based specials
/// are handled here.
fn special_profile_id_for(process: &Process) -> Option<&'static str> {
    if process.pid == UNIDENTIFIED_PROCESS_ID {
        return Some(UNIDENTIFIED_PROFILE_ID);
    }
    if process.pid == UNSOLICITED_PROCESS_ID {
        return Some(pm_profile::UNSOLICITED_PROFILE_ID);
    }
    if process.pid == SYSTEM_PROCESS_ID {
        return Some(SYSTEM_PROFILE_ID);
    }
    if process.pid == std::process::id() as i32 {
        return Some(PORTMASTER_PROFILE_ID);
    }
    // System resolver paths, from Go `service/process/profile.go`.
    const RESOLVER_PATHS: &[&str] = &[
        "/lib/systemd/systemd-resolved",
        "/usr/lib/systemd/systemd-resolved",
        "/lib64/systemd/systemd-resolved",
        "/usr/lib64/systemd/systemd-resolved",
        "/usr/bin/nscd",
        "/usr/sbin/nscd",
        "/usr/bin/dnsmasq",
        "/usr/sbin/dnsmasq",
    ];
    if RESOLVER_PATHS.contains(&process.path.as_str()) {
        return Some(SYSTEM_RESOLVER_PROFILE_ID);
    }
    if process
        .tags
        .iter()
        .any(|t| t.key == "svchost" && t.value.eq_ignore_ascii_case("Dnscache"))
    {
        return Some(SYSTEM_RESOLVER_PROFILE_ID);
    }
    None
}

/// Builds a stable, tag-fingerprint-based profile for packaged apps and
/// interpreters, like Go `Process.CreateProfileCallback`. Returns `None` when
/// the process carries no profile-defining tag.
fn tag_profile_for(process: &Process) -> Option<Profile> {
    let md = process.matching_data();
    let path = md.path().to_string();

    if let Some(app_name_tag) = md.tags().iter().find(|tag| tag.key == "winstore-app-name") {
        let name = if app_name_tag.value.is_empty() {
            pm_profile::binmeta::generate_binary_name_from_path(&path)
        } else {
            app_name_tag.value.clone()
        };
        let mut fingerprints = vec![Fingerprint::new(
            FINGERPRINT_TYPE_TAG,
            "winstore-app-name",
            FINGERPRINT_OPERATION_EQUALS,
            &app_name_tag.value,
        )];
        if let Some(pub_tag) = md
            .tags()
            .iter()
            .find(|tag| tag.key == "winstore-publisher-id")
        {
            fingerprints.push(Fingerprint::new(
                FINGERPRINT_TYPE_TAG,
                "winstore-publisher-id",
                FINGERPRINT_OPERATION_EQUALS,
                &pub_tag.value,
            ));
        }
        return Some(Profile::new(Profile {
            source: SOURCE_LOCAL.to_string(),
            name,
            presentation_path: path.clone(),
            use_presentation_path: !path.is_empty(),
            fingerprints,
            ..Profile::default()
        }));
    }

    // Order mirrors Go's tag registry: appimage, flatpak, interpreter, snap, svchost.
    let (key, value) = [
        "app-image-path",
        "app-image-mount-id",
        "flatpak-id",
        "python-script",
        "shell-script",
        "perl-script",
        "ruby-script",
        "nodejs-script",
        "snap-name",
        "svchost",
        "ip",
    ]
    .into_iter()
    .find_map(|key| md.tags().iter().find(|tag| tag.key == key).map(|t| (key, t.value.clone())))?;
    let name = if value.is_empty() {
        pm_profile::binmeta::generate_binary_name_from_path(&path)
    } else {
        value.clone()
    };
    Some(Profile::new(Profile {
        source: SOURCE_LOCAL.to_string(),
        name,
        presentation_path: path.clone(),
        use_presentation_path: !path.is_empty(),
        fingerprints: vec![Fingerprint::new(
            FINGERPRINT_TYPE_TAG,
            key,
            FINGERPRINT_OPERATION_EQUALS,
            &value,
        )],
        ..Profile::default()
    }))
}

/// Profiles of the local source and their layered views, keyed by process key.
pub struct CoreProfiles {
    config: Arc<Config>,
    global: Arc<GlobalProfileConfig>,
    store: ProfileStore,
    profiles: RwLock<Vec<Profile>>,
    profile_create_lock: Mutex<()>,
    layered: RwLock<std::collections::HashMap<String, Arc<LayeredProfile>>>,
    process_cache: RwLock<Option<Arc<ProcessCache>>>,
    notifications: RwLock<Option<Arc<pm_notifications::Notifications>>>,
    xray_pid: Arc<AtomicU32>,
    zapret_pids: Arc<RwLock<std::collections::HashSet<u32>>>,
}

/// Maximum cached layered profile entries before evicting exited/stale entries.
const MAX_LAYERED_CACHE: usize = 2048;

impl CoreProfiles {
    fn insert_layered_cached(&self, key: String, layered: Arc<LayeredProfile>) {
        let process_cache = self
            .process_cache
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        let mut cache = self
            .layered
            .write()
            .unwrap_or_else(|error| error.into_inner());
        if cache.len() >= MAX_LAYERED_CACHE && !cache.contains_key(&key) {
            if let Some(ref pcache) = process_cache {
                let alive_keys: std::collections::HashSet<String> = pcache
                    .all()
                    .into_values()
                    .map(|p| p.key().to_string())
                    .collect();
                cache.retain(|k, _| alive_keys.contains(k));
            }
            if cache.len() >= MAX_LAYERED_CACHE {
                let target_drop = cache.len() / 2;
                let drop_keys: Vec<String> = cache.keys().take(target_drop).cloned().collect();
                for k in drop_keys {
                    cache.remove(&k);
                }
            }
        }
        cache.insert(key, layered);
    }

    /// Loads all local profiles from the `core` database.
    pub fn new(
        config: Arc<Config>,
        global: Arc<GlobalProfileConfig>,
        store: ProfileStore,
        xray_pid: Arc<AtomicU32>,
        zapret_pids: Arc<RwLock<std::collections::HashSet<u32>>>,
    ) -> Result<CoreProfiles, String> {
        if let Ok(migrated) = store.migrate_legacy_configs() {
            if migrated > 0 {
                tracing::info!(migrated, "profile: migrated legacy config values");
            }
        }
        let profiles = store.all(SOURCE_LOCAL).map_err(|error| error.to_string())?;
        Ok(CoreProfiles {
            config,
            global,
            store,
            profiles: RwLock::new(profiles),
            profile_create_lock: Mutex::new(()),
            layered: RwLock::new(std::collections::HashMap::new()),
            process_cache: RwLock::new(None),
            notifications: RwLock::new(None),
            xray_pid,
            zapret_pids,
        })
    }

    /// Attaches the notification registry so newly detected apps can notify the user.
    pub fn set_notifications(&self, notifications: Arc<pm_notifications::Notifications>) {
        *self
            .notifications
            .write()
            .unwrap_or_else(|error| error.into_inner()) = Some(notifications);
    }

    fn notify_new_app(&self, profile: &Profile) {
        if profile.internal {
            return;
        }
        if !self
            .config
            .get_as_bool(pm_firewall::CFG_OPTION_NOTIFY_NEW_APPS_KEY, true)()
        {
            return;
        }
        let notifications = self
            .notifications
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        let Some(notifications) = notifications else {
            return;
        };
        let display_name = if profile.name.is_empty() {
            profile.id.as_str()
        } else {
            profile.name.as_str()
        };
        let path = profile.presentation_path.trim();
        let message = if path.is_empty() {
            format!("New application profile created: {display_name}")
        } else {
            format!("{display_name} ({path})")
        };
        let now_ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let scoped_id = pm_profile::make_scoped_id(&profile.source, &profile.id);
        let mut notification = pm_notifications::Notification::info(
            &format!("filter:new-app-{}", profile.id),
            "New App Detected",
            &message,
        )
        .with_expiry(now_ts + 60);
        notification.category = "Privacy Filter".to_string();
        notification.show_on_system = true;
        notification.available_actions = vec![
            pm_notifications::Action::new("open-profile", "Open App").with_type(
                pm_notifications::ACTION_TYPE_OPEN_PROFILE,
                serde_json::json!(scoped_id),
            ),
            pm_notifications::Action::new("dismiss", "Dismiss"),
        ];
        notifications.notify(notification);
    }

    /// Exposes the tracked active Xray child PID slot (for tests & firewall checks).
    pub fn xray_pid_slot(&self) -> &Arc<AtomicU32> {
        &self.xray_pid
    }

    /// Exposes the tracked active Zapret child PIDs set.
    pub fn zapret_pids_slot(&self) -> &Arc<RwLock<std::collections::HashSet<u32>>> {
        &self.zapret_pids
    }

    /// Collects all per-app Zapret overrides from active local profiles.
    pub fn collect_zapret_overrides(&self) -> Vec<pm_zapret::AppZapretOverride> {
        let profiles = self
            .profiles
            .read()
            .unwrap_or_else(|error| error.into_inner());
        profiles
            .iter()
            .filter_map(|p| {
                let lp = LayeredProfile::new(Arc::new(p.clone()), &self.config, &self.global);
                let mode = lp.zapret_mode();
                let profile_id = lp.zapret_profile_id();
                let custom_args = lp.zapret_custom_args();
                if mode.is_empty() && profile_id.is_empty() && custom_args.is_empty() {
                    return None;
                }
                Some(pm_zapret::AppZapretOverride {
                    app_id: p.id.clone(),
                    mode,
                    profile_id,
                    custom_args,
                    process_names: extract_profile_process_names(p),
                })
            })
            .collect()
    }

    /// Collects all unique non-empty per-app `spn/xrayNodeId` overrides from active local profiles.
    pub fn collect_xray_node_ids(&self) -> Vec<String> {
        let profiles = self
            .profiles
            .read()
            .unwrap_or_else(|error| error.into_inner());
        let mut ids: Vec<String> = profiles
            .iter()
            .filter_map(|p| {
                let lp = LayeredProfile::new(Arc::new(p.clone()), &self.config, &self.global);
                if lp.spn_override() == Some(false) {
                    return None;
                }
                let id = lp.xray_node_id();
                (!id.is_empty()).then_some(id)
            })
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }

    /// Reloads the profiles and drops the layered views.
    pub fn refresh(&self) -> Result<(), String> {
        let profiles = self
            .store
            .all(SOURCE_LOCAL)
            .map_err(|error| error.to_string())?;
        *self.profiles.write().unwrap_or_else(|error| error.into_inner()) = profiles;
        self.layered
            .write()
            .unwrap_or_else(|error| error.into_inner())
            .clear();
        Ok(())
    }

    /// Returns the layered profile of a process, caching it by process key.
    pub fn layered_for(&self, process: &Process) -> Option<Arc<LayeredProfile>> {
        let key = process.key().to_string();
        if let Some(profile) = self
            .layered
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .get(&key)
        {
            return Some(Arc::clone(profile));
        }

        let md = process.matching_data();

        // Special processes get a fixed-ID profile (Go `getSpecialProfileID`
        // + `GetLocalProfile`). Load the persisted one or create it.
        if let Some(special_id) = special_profile_id_for(process) {
            let existing = self.store.get(special_id).ok().or_else(|| {
                let _create_guard = self
                    .profile_create_lock
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                self.store.get(special_id).ok().or_else(|| {
                    create_special_profile(special_id, md.path()).inspect(|profile| {
                        if let Err(error) = self.store.save(profile) {
                            tracing::warn!(%error, id = profile.id, "profile: failed to save special profile");
                        }
                        let mut profiles = self
                            .profiles
                            .write()
                            .unwrap_or_else(|error| error.into_inner());
                        if !profiles.iter().any(|p| p.id == profile.id && p.source == profile.source) {
                            profiles.push(profile.clone());
                        }
                    })
                })
            });
            if let Some(profile) = existing {
                let scoped_id = pm_profile::make_scoped_id(&profile.source, &profile.id);
                if let Some(cache) = self
                    .process_cache
                    .read()
                    .unwrap_or_else(|error| error.into_inner())
                    .as_ref()
                {
                    cache.set_primary_profile(process.pid, &scoped_id);
                }
                let layered = Arc::new(LayeredProfile::new(
                    Arc::new(profile),
                    &self.config,
                    &self.global,
                ));
                self.insert_layered_cached(key, Arc::clone(&layered));
                return Some(layered);
            }
        }

        let existing = {
            let profiles = self
                .profiles
                .read()
                .unwrap_or_else(|error| error.into_inner());
            pm_profile::find_matching_profile(&profiles, &md).map(|match_| match_.profile.clone())
        };
        let matching = match existing {
            Some(profile) => profile,
            None => {
                let _create_guard = self
                    .profile_create_lock
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                let recheck = {
                    let profiles = self
                        .profiles
                        .read()
                        .unwrap_or_else(|error| error.into_inner());
                    pm_profile::find_matching_profile(&profiles, &md)
                        .map(|match_| match_.profile.clone())
                };
                if let Some(profile) = recheck {
                    profile
                } else if let Some(created) = tag_profile_for(process) {
                    // Packaged apps and interpreters get a stable tag fingerprint
                    // (Go `CreateProfileCallback`), before the generic path fallback.
                    if let Err(error) = self.store.save(&created) {
                        tracing::warn!(%error, "profile: failed to save tag profile");
                    } else {
                        let mut profiles = self
                            .profiles
                            .write()
                            .unwrap_or_else(|error| error.into_inner());
                        if !profiles.iter().any(|p| p.id == created.id && p.source == created.source) {
                            profiles.push(created.clone());
                        }
                        drop(profiles);
                        self.notify_new_app(&created);
                    }
                    created
                } else {
                    // Go creates and persists a default profile for unidentified
                    // processes. Without this the UI never sees new apps and
                    // their connections never get history_enabled.
                    let path = md.path().to_string();
                    let matching_path = if md.matching_path().is_empty() {
                        path.clone()
                    } else {
                        md.matching_path().to_string()
                    };
                    let mut created = Profile::new(Profile {
                        source: SOURCE_LOCAL.to_string(),
                        presentation_path: path.clone(),
                        use_presentation_path: true,
                        fingerprints: vec![Fingerprint::new(
                            FINGERPRINT_TYPE_PATH,
                            "",
                            FINGERPRINT_OPERATION_EQUALS,
                            &matching_path,
                        )],
                        ..Profile::default()
                    });
                    created.name = pm_profile::binmeta::generate_binary_name_from_path(&path);
                    if let Err(error) = self.store.save(&created) {
                        tracing::warn!(%error, "profile: failed to save created profile");
                    } else {
                        let mut profiles = self
                            .profiles
                            .write()
                            .unwrap_or_else(|error| error.into_inner());
                        if !profiles.iter().any(|p| p.id == created.id && p.source == created.source) {
                            profiles.push(created.clone());
                        }
                        drop(profiles);
                        self.notify_new_app(&created);
                    }
                    created
                }
            }
        };
        let scoped_id = pm_profile::make_scoped_id(&matching.source, &matching.id);
        if let Some(cache) = self
            .process_cache
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
        {
            cache.set_primary_profile(process.pid, &scoped_id);
        }
        let layered = Arc::new(LayeredProfile::new(
            Arc::new(matching),
            &self.config,
            &self.global,
        ));
        self.insert_layered_cached(key, Arc::clone(&layered));
        Some(layered)
    }

    /// Attaches the process cache so resolved profiles can be written back
    /// to the process (`PrimaryProfileID`), like Go.
    pub fn set_process_cache(&self, cache: Arc<ProcessCache>) {
        *self
            .process_cache
            .write()
            .unwrap_or_else(|error| error.into_inner()) = Some(cache);
    }

    /// Returns the store, used to load outdated profiles.
    pub fn store(&self) -> &ProfileStore {
        &self.store
    }

    /// Returns the layered view of a local profile by its ID, used by the
    /// netquery history retention callback.
    pub fn layered_for_id(&self, id: &str) -> Option<Arc<LayeredProfile>> {
        let profile = self.store.get(id).ok()?;
        Some(Arc::new(LayeredProfile::new(
            Arc::new(profile),
            &self.config,
            &self.global,
        )))
    }

    /// Collects unambiguous 16-byte Linux task `comm` names for profiles that
    /// block all Internet traffic without custom endpoint or VPN overrides.
    #[cfg(target_os = "linux")]
    pub fn collect_ebpf_blocked_comms(&self) -> Vec<[u8; 16]> {
        const AMBIGUOUS_INTERPRETERS: &[&str] = &[
            "sh", "bash", "zsh", "fish", "dash", "python", "python3", "perl", "ruby", "node",
            "nodejs", "java", "javaw", "dotnet", "php", "lua", "awk", "env", "sudo", "su",
            "systemd", "portmaster-core", "portmaster-qt", "xray-rust", "nfqws", "nfqws2",
        ];
        let profiles = self
            .profiles
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut counts: HashMap<String, usize> = HashMap::new();
        for p in &profiles {
            if p.internal {
                continue;
            }
            for name in extract_profile_process_names(p) {
                *counts.entry(name).or_default() += 1;
            }
        }
        let mut out = Vec::new();
        for p in profiles {
            if p.internal {
                continue;
            }
            let layered = LayeredProfile::new(Arc::new(p.clone()), &self.config, &self.global);
            let full_block = layered.block_scope_internet()
                && !layered.local_endpoints().is_set()
                && !layered.local_service_endpoints().is_set()
                && layered.spn_override() != Some(true);
            if !full_block {
                continue;
            }
            for exact_name in extract_profile_process_names_exact(&p) {
                let lower = exact_name.to_lowercase();
                if counts.get(&lower).copied().unwrap_or(0) != 1 {
                    continue;
                }
                if AMBIGUOUS_INTERPRETERS.contains(&lower.as_str()) {
                    continue;
                }
                // Linux task->comm is case-sensitive and truncated to 15 bytes + NUL.
                let mut key = [0u8; 16];
                let bytes = exact_name.as_bytes();
                let n = bytes.len().min(15);
                key[..n].copy_from_slice(&bytes[..n]);
                out.push(key);
                if exact_name != lower {
                    let mut low_key = [0u8; 16];
                    let lbytes = lower.as_bytes();
                    let ln = lbytes.len().min(15);
                    low_key[..ln].copy_from_slice(&lbytes[..ln]);
                    out.push(low_key);
                }
            }
        }
        out
    }

    /// Resolves a Linux `comm` string back to `(profile_key, profile_name, binary_path)`.
    #[cfg(target_os = "linux")]
    pub fn find_profile_by_comm(&self, comm: &str) -> Option<(String, String, String)> {
        let needle = comm.trim().to_lowercase();
        let needle_bytes = needle.as_bytes();
        if needle_bytes.is_empty() {
            return None;
        }
        let profiles = self.profiles.read().unwrap_or_else(|e| e.into_inner());
        for p in profiles.iter() {
            if p.internal {
                continue;
            }
            let names = extract_profile_process_names(p);
            if names.iter().any(|n| {
                let nb = n.as_bytes();
                &nb[..nb.len().min(15)] == needle_bytes
            }) {
                let key = format!("{}/{}", p.source, p.id);
                let name = if p.name.is_empty() {
                    p.id.clone()
                } else {
                    p.name.clone()
                };
                return Some((key, name, p.presentation_path.clone()));
            }
        }
        None
    }
}

/// Production implementation of the firewall prompt environment.
///
/// The prompt notification is created synchronously from the packet path, like
/// Go's `createPrompt`; the async wait for an answer (and applying the verdict
/// back to the connection) stays in `pm_firewall::prompt` and is left to the
/// notification/action handler. The public `FirewallEnv::prompt` hook cannot
/// await, so we create the notification and let the UI response save the rule
/// via the action handler, matching Go's timeout semantics.
pub struct CorePromptEnv {
    config: Arc<Config>,
    notifications: Arc<pm_notifications::Notifications>,
    profiles: Arc<CoreProfiles>,
}

impl CorePromptEnv {
    pub fn new(
        config: Arc<Config>,
        notifications: Arc<pm_notifications::Notifications>,
        profiles: Arc<CoreProfiles>,
    ) -> Arc<CorePromptEnv> {
        Arc::new(CorePromptEnv {
            config,
            notifications,
            profiles,
        })
    }
}

static PROMPT_SAVING_LOCK: RwLock<()> = RwLock::new(());

impl PromptEnv for CorePromptEnv {
    fn ask_timeout(&self) -> i64 {
        self.config
            .get_as_int("filter/askTimeout", 60)()
            .max(1)
    }

    fn ask_with_system_notifications(&self) -> bool {
        self.config
            .get_as_bool("filter/askWithSystemNotifications", true)()
    }

    fn notifications(&self) -> Arc<pm_notifications::Notifications> {
        Arc::clone(&self.notifications)
    }

    fn local_profile(&self, conn: &pm_network::Connection) -> Option<PromptProfile> {
        let process = conn.process.as_ref()?;
        let info = self.profiles.local_profile(process)?;
        let full = self.profiles.store().get(&info.id).ok()?;
        Some(PromptProfile {
            source: info.source,
            id: info.id,
            name: info.name,
            linked_path: if full.presentation_path.is_empty() {
                full.linked_path
            } else {
                full.presentation_path
            },
        })
    }

    fn save_response(
        &self,
        profile_id: &str,
        domain: &str,
        ip: Option<IpAddr>,
        action: &str,
    ) -> Result<(), String> {
        if action == CANCEL_PROMPT {
            return Ok(());
        }
        let _guard = PROMPT_SAVING_LOCK
            .write()
            .unwrap_or_else(|error| error.into_inner());
        let (rule, is_service) = endpoint_rule(domain, ip, action)?;
        // Reload the profile to avoid overwriting concurrent changes.
        let mut profile = self
            .profiles
            .store()
            .get(profile_id)
            .map_err(|error| format!("load profile {profile_id}: {error}"))?;
        if is_service {
            profile.add_service_endpoint(&rule);
        } else {
            profile.add_endpoint(&rule);
        }
        self.profiles
            .store()
            .save(&profile)
            .map_err(|error| format!("save profile {profile_id}: {error}"))
    }
}

impl ProfileLookup for CoreProfiles {
    fn local_profile(&self, process: &Process) -> Option<LocalProfileInfo> {
        let layered = self.layered_for(process)?;
        let local = layered.local_profile();
        Some(LocalProfileInfo {
            id: local.id.clone(),
            name: local.name.clone(),
            source: local.source.clone(),
            internal: local.internal,
            enable_history: layered.enable_history(),
            revision_cnt: layered.revision(),
        })
    }

    fn profile_source(&self, process: &Process, _option_key: &str) -> Option<String> {
        // The layered profile does not expose which layer supplied an option;
        // the local profile is the best available source for the reason.
        self.layered_for(process)
            .map(|layered| layered.local_profile().id.clone())
    }
}

impl LayeredProfileLookup for CoreProfiles {
    fn layered_profile(&self, process: &Process) -> Option<Arc<LayeredProfile>> {
        self.layered_for(process)
    }
}

impl SplitTunnelProfiles for CoreProfiles {
    fn profile_revision(&self, process: &Process) -> Option<u64> {
        self.layered_for(process).map(|layered| {
            if layered.needs_update() {
                layered.update(|id| {
                    self.store
                        .get(id)
                        .map_err(|error| error.to_string())
                })
            } else {
                layered.revision()
            }
        })
    }

    fn use_split_tun(&self, process: &Process) -> bool {
        if is_active_xray_pid(&self.xray_pid, process)
            || is_active_zapret_pid(&self.zapret_pids, process)
        {
            return false;
        }

        // Only the Split Tunnel module controls Split Tunnel. VPN/Xray is
        // handled separately below; do not treat `spn/use` as Split Tunnel.
        let splittun_enabled = self.config.get_as_bool("splittun/enable", false)();
        if !splittun_enabled {
            return false;
        }

        self.layered_for(process).is_some_and(|layered| layered.use_split_tun())
    }

    fn split_tun_proxy(&self, process: &Process) -> String {
        self.layered_for(process)
            .map(|layered| layered.split_tun_proxy())
            .unwrap_or_default()
    }

    fn split_tun_interface(&self, process: &Process) -> String {
        self.layered_for(process)
            .map(|layered| layered.split_tun_interface())
            .unwrap_or_default()
    }

    fn match_split_tun_usage_policy(
        &self,
        process: &Process,
        entity: &mut pm_intel::Entity,
    ) -> pm_endpoints::EpResult {
        self.layered_for(process)
            .map(|layered| layered.match_split_tun_usage_policy(entity).0)
            .unwrap_or(pm_endpoints::EpResult::NoMatch)
    }
}

/// Environment of the core firewall.
pub struct CoreFirewallEnv {
    own_pid: i32,
    config: Arc<Config>,
    addresses: Arc<pm_netenv::AddressCache>,
    custom_lists: ServiceCustomLists,
    profiles: Arc<CoreProfiles>,
    resolver: Arc<ResolverService>,
    unbreak_lists: Arc<pm_intel::FilterLists>,
    ip_info: Arc<IpInfoStore>,
    split_tunnel: Arc<SplitTunnelEnvAdapter>,
    tunnel_adapter: Arc<SplitTunnelEnvAdapter>,
    compat: Arc<pm_compat::Compat>,
    api_endpoint: Option<(IpAddr, u16)>,
    filter_enabled: AtomicBool,
    permanent_verdicts: AtomicBool,
    dns_interception: AtomicBool,
    /// Interoperability verdicts, registered lazily by the interop module.
    interop: Arc<pm_interop::Interop>,
    verdict_enabled: Arc<AtomicBool>,
    /// Prompts the user about connections whose default action is "ask".
    prompt_env: Arc<CorePromptEnv>,
    /// Traffic inspectors run from the packet verdict handler (Go
    /// `service/firewall/inspection`).
    inspectors: Arc<InspectorRegistry>,
    /// Shared map of per-app Xray/WireGuard node ID -> local inbound port.
    xray_node_ports: Arc<RwLock<HashMap<String, u16>>>,
    /// Zapret DPI bypass service for per-app slot routing.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    zapret: Arc<pm_zapret::Zapret>,
}

impl CoreFirewallEnv {
    /// Builds the environment from the core modules and the split tunnel
    /// adapter.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: &Arc<Config>,
        local_addr: std::net::SocketAddr,
        resolver: Arc<ResolverService>,
        unbreak_lists: Arc<pm_intel::FilterLists>,
        custom_lists: ServiceCustomLists,
        profiles: Arc<CoreProfiles>,
        split_tunnel: Arc<SplitTunnelEnvAdapter>,
        tunnel_adapter: Arc<SplitTunnelEnvAdapter>,
        ip_info: Arc<IpInfoStore>,
        compat: Arc<pm_compat::Compat>,
        interop: Arc<pm_interop::Interop>,
        verdict_enabled: Arc<AtomicBool>,
        prompt_env: Arc<CorePromptEnv>,
        xray_node_ports: Arc<RwLock<HashMap<String, u16>>>,
        zapret: Arc<pm_zapret::Zapret>,
    ) -> CoreFirewallEnv {
        let api_endpoint = local_addr.ip().is_loopback().then(|| (local_addr.ip(), local_addr.port()));

        CoreFirewallEnv {
            own_pid: std::process::id() as i32,
            config: Arc::clone(config),
            addresses: Arc::clone(&pm_netenv::network().addresses),
            custom_lists,
            profiles,
            resolver,
            unbreak_lists,
            ip_info,
            split_tunnel,
            tunnel_adapter,
            compat,
            api_endpoint,
            filter_enabled: AtomicBool::new(config.get_as_bool("filter/enable", true)()),
            permanent_verdicts: AtomicBool::new(
                config.get_as_bool("filter/permanentVerdicts", true)(),
            ),
            dns_interception: AtomicBool::new(
                config.get_as_bool("filter/dnsQueryInterception", true)(),
            ),
            interop,
            verdict_enabled,
            prompt_env,
            inspectors: Arc::new(InspectorRegistry::new()),
            xray_node_ports,
            zapret,
        }
    }

    /// Refreshes the option flags after a config change.
    pub fn refresh_options(&self, config: &Arc<Config>) {
        self.filter_enabled
            .store(config.get_as_bool("filter/enable", true)(), Ordering::SeqCst);
        self.permanent_verdicts.store(
            config.get_as_bool("filter/permanentVerdicts", true)(),
            Ordering::SeqCst,
        );
        self.dns_interception.store(
            config.get_as_bool("filter/dnsQueryInterception", true)(),
            Ordering::SeqCst,
        );
    }

    /// Returns whether the privacy filter is enabled.
    pub fn filter_enabled(&self) -> bool {
        self.filter_enabled.load(Ordering::SeqCst)
    }

    /// Returns the IP info store for the DNS hook.
    pub fn ip_info(&self) -> &Arc<IpInfoStore> {
        &self.ip_info
    }

    /// Returns the profiles for the DNS hook.
    pub fn profiles(&self) -> &Arc<CoreProfiles> {
        &self.profiles
    }

    /// Returns the inspector registry used by the packet verdict handler.
    pub fn inspectors(&self) -> &Arc<InspectorRegistry> {
        &self.inspectors
    }

    fn node_ignores_lan(&self, node_id: &str) -> bool {
        let key = if node_id.is_empty() {
            pm_xray::manager::LAN_VIA_VPN_PREFIX.to_string()
        } else {
            format!("{}{node_id}", pm_xray::manager::LAN_VIA_VPN_PREFIX)
        };
        self.xray_node_ports
            .read()
            .ok()
            .is_some_and(|ports| ports.contains_key(&key))
    }

    /// Returns `socks5://127.0.0.1:<port>` when an active userspace ByeDPI slot
    /// claims this connection.
    fn byedpi_proxy_for_conn(&self, conn: &pm_network::Connection) -> Option<String> {
        if !self.zapret.needs_local_proxy() {
            return None;
        }
        if conn.inbound
            || conn.tunneled
            || conn.pid == self.own_pid
            || (conn.ip_protocol != pm_network::protocol::TCP
                && conn.ip_protocol != pm_network::protocol::UDP)
        {
            return None;
        }
        let entity = conn.entity.as_ref()?;
        if entity.ip_scope.is_localhost()
            || entity.ip_scope.is_lan()
            || entity.port == 0
            || entity.port == 53
        {
            return None;
        }
        let process = conn.process.as_ref()?;
        if process.pid <= 0
            || is_active_xray_pid(self.profiles.xray_pid_slot(), process)
            || is_active_zapret_pid(self.profiles.zapret_pids_slot(), process)
        {
            return None;
        }
        let app_id = self
            .profiles
            .layered_for(process)
            .map(|lp| {
                if lp.needs_update() {
                    let id = lp.local_profile().id.clone();
                    let _ = lp.update(|_| self.profiles.store().get(&id).map_err(|e| e.to_string()));
                }
                lp.local_profile().id.clone()
            })
            .unwrap_or_default();
        self.zapret
            .byedpi_proxy_for_connection(&app_id, conn.ip_protocol, entity.port, &entity.domain)
    }

    /// Returns `(upstream_proxy_url, supports_udp)` for the local Xray inbound,
    /// using the per-app node's dedicated local inbound port when available.
    pub fn xray_upstream_proxy_for_node(&self, node_id: &str) -> (String, bool) {
        let default_port = self
            .config
            .get_as_int("xray/inboundPort", 1080)()
            .clamp(1, i64::from(u16::MAX)) as u16;
        let port = if !node_id.is_empty() {
            self.xray_node_ports
                .read()
                .ok()
                .and_then(|ports| ports.get(node_id).copied())
                .filter(|&p| p > 0)
                .unwrap_or(default_port)
        } else {
            default_port
        };
        let is_http = self
            .config
            .get_as_string("xray/inboundProtocol", "socks")()
            .eq_ignore_ascii_case("http");
        if is_http {
            (format!("http://127.0.0.1:{port}"), false)
        } else {
            (format!("socks5h://127.0.0.1:{port}"), true)
        }
    }
}

impl FirewallEnv for CoreFirewallEnv {
    fn own_pid(&self) -> i32 {
        self.own_pid
    }

    fn is_my_ip(&self, ip: IpAddr) -> Result<bool, String> {
        self.addresses.is_my_ip(ip)
    }

    fn local_network(&self, ip: IpAddr) -> Result<Option<LocalNetwork>, String> {
        Ok(self
            .addresses
            .get_local_network(ip)?
            .map(|network| LocalNetwork {
                ip: network.network,
                prefix_len: network.prefix_len,
            }))
    }

    fn multicast_request(
        &self,
        _conn: &pm_network::Connection,
        _network: &LocalNetwork,
    ) -> Option<MulticastRequest> {
        // Go `network.GetMulticastRequestConn` is not ported yet.
        None
    }

    fn online_status(&self) -> OnlineStatus {
        pm_netenv::shared().online_status()
    }

    fn is_connectivity_domain(&self, domain: &str) -> bool {
        let portal_domain = pm_netenv::shared()
            .captive_portal()
            .map(|portal| portal.domain)
            .unwrap_or_default();
        pm_netenv::is_connectivity_domain(domain, &portal_domain)
    }

    fn resolver_disabled(&self) -> bool {
        self.resolver.is_disabled()
    }

    fn report_secure_dns_bypass(&self, process: Option<&Process>) {
        if !self
            .config
            .get_as_bool(crate::service::CFG_NOTIFY_BLOCKED_BYPASS, true)()
        {
            return;
        }
        let Some(process) = process else {
            return;
        };
        if is_active_xray_pid(self.profiles.xray_pid_slot(), process)
            || is_active_zapret_pid(self.profiles.zapret_pids_slot(), process)
        {
            return;
        }
        let Some(layered) = self.profiles.layered_for(process) else {
            return;
        };
        let profile = layered.local_profile();
        if profile.id == UNIDENTIFIED_PROFILE_ID {
            return;
        }
        self.compat
            .report_secure_dns_bypass(&profile.id, &profile.name, &process.path);
    }

    fn unbreak_filter_list_ids(&self) -> Vec<String> {
        pm_intel::unbreak_filter_list_ids(self.unbreak_lists.cache())
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    fn custom_lists(&self) -> &dyn CustomLists {
        &self.custom_lists
    }

    fn load_local_profile(&self, id: &str) -> Result<Profile, String> {
        self.profiles.store().get(id).map_err(|error| error.to_string())
    }

    fn prompt(&self, conn: &mut pm_network::Connection) {
        // Create a real interactive prompt notification (Go `createPrompt`):
        // the user can respond from the UI, and the action handler persists the
        // resulting endpoint rule to the profile. The hook is synchronous, so
        // — exactly like Go after its decision timeout — the current packet is
        // denied with the "waiting" reason; the saved rule applies to the next
        // connection. The async wait inside `pm_firewall::prompt` is only used
        // by tests, which run with a tokio runtime.
        if let Some(handle) = create_prompt(conn, Arc::clone(&self.prompt_env) as Arc<dyn PromptEnv>)
        {
            conn.set_prompt(handle);
        }
        conn.deny(
            "prompting in progress, please respond to prompt",
            "filter/defaultAction",
        );
    }

    fn blocked_apps_via_vpn(&self) -> bool {
        self.config.get_as_bool("xray/blockedAppsViaVpn", false)()
            && self.config.get_as_bool("spn/enable", false)()
            && self.tunnel_adapter.is_ready()
    }

    fn is_internal_tunnel_process(&self, process: &Process) -> bool {
        is_active_xray_pid(self.profiles.xray_pid_slot(), process)
            || is_active_zapret_pid(self.profiles.zapret_pids_slot(), process)
    }
}

fn is_voice_client(conn: &pm_network::Connection, domain: &str) -> bool {
    let client = |name: &str| {
        let name = name.rsplit(['/', '\\']).next().unwrap_or("").to_ascii_lowercase();
        matches!(name.trim_end_matches(".exe"),
            "discord" | "discordcanary" | "discordptb" | "discorddevelopment" |
            "vesktop" | "equibop" | "legcord" | "armcord" | "webcord")
    };
    let ctx = &conn.process_context;
    let host = domain.trim_end_matches('.').to_ascii_lowercase();
    conn.process.as_ref().is_some_and(|p| client(&p.name))
        || client(&ctx.process_name) || client(&ctx.binary_path)
        || client(&ctx.profile_name)
        || host.ends_with(".discord.media") || host.ends_with(".discord.gg")
}

fn voice_remote(conn: &pm_network::Connection, own_pid: i32) -> Option<std::net::SocketAddr> {
    let entity = conn.entity.as_ref()?;
    if conn.ip_protocol != pm_network::protocol::UDP || conn.inbound || conn.ended != 0
        || conn.pid <= 0 || conn.pid == own_pid || entity.ip_scope != pm_netstate::IpScope::Global
        || !matches!(entity.port, 19294..=19344 | 50000..=65535)
        || !is_voice_client(conn, &entity.domain)
    {
        return None;
    }
    Some((pm_network::canonical_ip(entity.ip?), entity.port).into())
}

fn active_voice_flow(network: &Network, own_pid: i32) -> Option<pm_zapret::autotune::VoiceFlow> {
    // Connections survive permanent firewall verdicts. This also finds calls
    // established before auto-tune, without recording any packet payload.
    network.get_all_connections().into_iter().filter_map(|shared| {
        let conn = shared.try_lock().ok()?;
        if !matches!(conn.verdict, pm_network::Verdict::Accept | pm_network::Verdict::RerouteToSplitTun)
            || conn.local_port == 0 { return None; }
        let remote = voice_remote(&conn, own_pid)?;
        let local_ip = pm_network::canonical_ip(conn.local_ip?);
        if local_ip.is_unspecified() || local_ip.is_ipv4() != remote.is_ipv4() {return None;}
        Some(pm_zapret::autotune::VoiceFlow {
            local: (local_ip, conn.local_port).into(),
            remote,
            started: conn.started,
            received: conn.bytes_received,
            direct: conn.verdict == pm_network::Verdict::Accept && !conn.tunneled,
        })
    }).max_by_key(|f| (f.started, f.remote.port() < 50000, f.local))
}

impl PacketEnv for CoreFirewallEnv {
    fn filter_enabled(&self) -> bool {
        self.filter_enabled.load(Ordering::SeqCst)
    }

    fn permanent_verdicts(&self) -> bool {
        self.permanent_verdicts.load(Ordering::SeqCst)
    }

    fn dns_query_interception(&self) -> bool {
        self.dns_interception.load(Ordering::SeqCst)
    }

    /// VPN/Xray routing (`RerouteToTunnel`, port `717`), separate from Split Tunnel (`719`).
    fn check_tunneling(&self, conn: &mut pm_network::Connection) {
        let is_localhost = conn
            .entity
            .as_ref()
            .is_some_and(|entity| entity.ip_scope.is_localhost());
        // Private addresses outside directly attached networks (e.g. a remote LAN
        // behind a WireGuard peer) are not reachable directly, so they may be tunneled.
        let is_attached_lan = conn.entity.as_ref().is_some_and(|entity| {
            if !entity.ip_scope.is_lan() {
                return false;
            }
            match entity.ip {
                Some(ip) if entity.ip_scope == pm_netstate::IpScope::SiteLocal => {
                    !matches!(self.addresses.get_local_network(ip), Ok(None))
                }
                _ => true,
            }
        });

        // Blocked connections normally never reach the tunnel: the block takes
        // absolute precedence, so a blocked app stays blocked even in VPN mode.
        // The opt-in `xray/blockedAppsViaVpn` setting lets apps blocked by
        // `filter/blockInternet` or `filter/defaultAction` reach the internet
        // through Xray when explicitly set to VPN mode (filter lists still block).
        let app_internet_blocked = conn.verdict == pm_network::Verdict::Block
            && conn.prompt.is_none()
            && matches!(
                conn.reason.option_key.as_str(),
                "filter/blockInternet" | "filter/defaultAction"
            );
        let blocked_via_vpn_allowed = app_internet_blocked && self.blocked_apps_via_vpn();
        let is_global = conn
            .entity
            .as_ref()
            .is_some_and(|entity| entity.ip_scope.is_global());

        if is_localhost
            || conn.inbound
            || (conn.verdict != pm_network::Verdict::Accept && !blocked_via_vpn_allowed)
            || (conn.ip_protocol != pm_network::protocol::TCP
                && conn.ip_protocol != pm_network::protocol::UDP)
            || conn.pid == self.own_pid
        {
            return;
        }

        // Fail closed when `check_connection_scope` deferred `filter/blockInternet`
        // for VPN override, if tunneling is currently unavailable or inapplicable.
        let fail_closed_if_blocked = |conn: &mut pm_network::Connection, layered: Option<&LayeredProfile>| {
            if is_global
                && conn.verdict == pm_network::Verdict::Accept
                && conn.reason.option_key != pm_profile::options::CFG_OPTION_ENDPOINTS_KEY
                && conn.reason.option_key != pm_firewall::NO_REASON_OPTION_KEY
                && layered.is_some_and(|lp| lp.block_scope_internet())
            {
                conn.deny(
                    "Internet access blocked",
                    pm_profile::options::CFG_OPTION_BLOCK_SCOPE_INTERNET_KEY,
                );
            }
        };

        if !self.config.get_as_bool("spn/enable", false)() {
            let layered = conn
                .process
                .as_ref()
                .and_then(|p| self.profiles.layered_for(p));
            fail_closed_if_blocked(conn, layered.as_deref());
            return;
        }

        let Some(process) = conn.process.as_ref() else {
            conn.failed(
                "no profile set",
                pm_profile::options::CFG_OPTION_USE_SPN_KEY,
            );
            return;
        };
        if is_active_xray_pid(self.profiles.xray_pid_slot(), process)
            || is_active_zapret_pid(self.profiles.zapret_pids_slot(), process)
        {
            return;
        }

        let Some(layered) = self.profiles.layered_for(process) else {
            conn.failed(
                "no profile set",
                pm_profile::options::CFG_OPTION_USE_SPN_KEY,
            );
            return;
        };
        if layered.needs_update() {
            let id = layered.local_profile().id.clone();
            let _ = layered.update(|_| self.profiles.store().get(&id).map_err(|e| e.to_string()));
        }
        conn.profile_revision_counter = layered.revision();

        if is_attached_lan && !self.node_ignores_lan(&layered.xray_node_id()) {
            fail_closed_if_blocked(conn, Some(&layered));
            return;
        }

        let Some(entity) = conn.entity.as_mut() else {
            return;
        };
        match layered.should_tunnel_entity(entity) {
            Ok((true, _)) => {}
            Ok((false, _)) => {
                fail_closed_if_blocked(conn, Some(&layered));
                return;
            }
            Err(_) => {
                conn.save_when_finished = true;
                conn.failed(
                    "failed to check Xray routing rules",
                    pm_profile::options::CFG_OPTION_SPN_USAGE_POLICY_KEY,
                );
                return;
            }
        }

        if !self.tunnel_adapter.is_ready() {
            conn.save_when_finished = true;
            conn.failed(
                "Xray tunnel proxy is not ready",
                pm_profile::options::CFG_OPTION_USE_SPN_KEY,
            );
            return;
        }

        let (_, supports_udp) = self.xray_upstream_proxy_for_node(&layered.xray_node_id());
        if conn.ip_protocol == pm_network::protocol::UDP && !supports_udp {
            conn.save_when_finished = true;
            conn.block(
                "UDP cannot be relayed when Xray inbound protocol is HTTP (use SOCKS5)",
                pm_profile::options::CFG_OPTION_USE_SPN_KEY,
            );
            return;
        }

        conn.save_when_finished = true;
        conn.tunneled = true;
        conn.verdict = pm_network::Verdict::RerouteToTunnel;
    }

    fn request_tunneling(&self, conn: &mut pm_network::Connection) -> Result<(), String> {
        let Some(process) = conn.process.as_ref() else {
            return Err("no profile set".to_string());
        };
        let node_id = self
            .profiles
            .layered_for(process)
            .map(|layered| {
                if layered.needs_update() {
                    let id = layered.local_profile().id.clone();
                    let _ = layered.update(|_| {
                        self.profiles.store().get(&id).map_err(|e| e.to_string())
                    });
                }
                layered.xray_node_id()
            })
            .unwrap_or_default();
        let (upstream_proxy, _) = self.xray_upstream_proxy_for_node(&node_id);
        let _ = self.tunnel_adapter.await_request(conn, "", &upstream_proxy)?;
        Ok(())
    }

    fn submit_icmp(&self, pkt: &dyn QueuedPacket) -> bool {
        if let Some(parsed) = pm_netenv::icmp::parse_icmp_v4(pkt.raw()) {
            struct CoreIcmpPacket {
                outbound: bool,
                dst: IpAddr,
                remote: IpAddr,
                parsed: pm_netenv::icmp::IcmpV4Packet,
            }
            impl pm_netenv::icmp::IcmpPacket for CoreIcmpPacket {
                fn load_packet_data(&mut self) -> Result<(), String> {
                    Ok(())
                }
                fn is_outbound(&self) -> bool {
                    self.outbound
                }
                fn destination(&self) -> IpAddr {
                    self.dst
                }
                fn remote_ip(&self) -> IpAddr {
                    self.remote
                }
                fn icmp_v4(&self) -> Option<&pm_netenv::icmp::IcmpV4Packet> {
                    Some(&self.parsed)
                }
            }
            let info = pkt.info();
            // A packet without a destination cannot be matched to any
            // listener; drop it instead of submitting a phantom 0.0.0.0.
            let Some(dst) = info.dst else {
                return false;
            };
            let remote = info.remote_ip().unwrap_or(dst);
            let packet = Box::new(CoreIcmpPacket {
                outbound: !info.inbound,
                dst,
                remote,
                parsed,
            });
            return pm_netenv::icmp::submit_packet(packet);
        }
        false
    }

    fn submit_system_integration_check(&self, _pkt: &dyn QueuedPacket) {
        self.compat.submit_system_integration_check_packet();
    }

    fn submit_dns_check_domain(&self, subdomain: &str) {
        self.compat.submit_dns_check_domain(subdomain);
    }

    fn api_endpoint(&self) -> Option<(IpAddr, u16)> {
        self.api_endpoint
    }

    fn ipv6_enabled(&self) -> bool {
        match self.addresses.get_assigned_addresses() {
            Ok((_, ipv6)) => !ipv6.is_empty(),
            Err(error) => {
                tracing::debug!(%error, "filter: failed to query assigned addresses for ipv6 check; falling back to stack probe");
                #[cfg(unix)]
                {
                    std::path::Path::new("/proc/net/if_inet6").exists()
                }
                #[cfg(not(unix))]
                {
                    true
                }
            }
        }
    }

    fn is_proxied_split_tunnel_connection(&self, conn: &pm_network::Connection) -> bool {
        self.split_tunnel.is_proxied_connection_info(conn)
            || self.tunnel_adapter.is_proxied_connection_info(conn)
    }

    fn check_split_tunneling(&self, conn: &mut pm_network::Connection) {
        pm_firewall::check_split_tunneling(conn, self.split_tunnel.as_ref());
        if conn.verdict == pm_network::Verdict::Accept
            && self.split_tunnel.is_ready()
            && self.byedpi_proxy_for_conn(conn).is_some()
        {
            conn.save_when_finished = true;
            conn.verdict = pm_network::Verdict::RerouteToSplitTun;
        }
    }

    fn observe_voice_discovery(&self, conn: &pm_network::Connection, pkt: &dyn pm_firewall::packet::QueuedPacket) {
        if !self.zapret.autotune.waiting_for_voice() {
            return;
        }
        if let (Some(addr), Some(data)) = (voice_remote(conn, self.own_pid), pkt.payload()) {
            self.zapret.autotune.observe_voice(addr, data);
        }
    }

    fn zapret_slot(&self, conn: &pm_network::Connection) -> Option<u8> {
        #[cfg(target_os = "linux")]
        {
            if conn.inbound
                || conn.tunneled
                || conn.pid == self.own_pid
                || (conn.ip_protocol != pm_network::protocol::TCP
                    && conn.ip_protocol != pm_network::protocol::UDP)
            {
                return None;
            }
            if let Some(entity) = conn.entity.as_ref() {
                if entity.ip_scope.is_lan() || entity.ip_scope.is_localhost() {
                    return None;
                }
            }
            let process = conn.process.as_ref()?;
            // Kernel sockets (e.g. a WireGuard server on 51820) and unattributed
            // packets must not be desynced by a strategy meant for apps.
            if process.pid <= 0 {
                return None;
            }
            if is_active_xray_pid(self.profiles.xray_pid_slot(), process)
                || is_active_zapret_pid(self.profiles.zapret_pids_slot(), process)
            {
                return None;
            }
            let app_id = self
                .profiles
                .layered_for(process)
                .map(|lp| lp.local_profile().id.clone())
                .unwrap_or_default();
            self.zapret.slot_for_app(&app_id)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = conn;
            None
        }
    }

    fn request_split_tunneling(&self, conn: &mut pm_network::Connection) -> Result<(), String> {
        let normal_split = self.split_tunnel.use_split_tun(conn)
            && matches!(
                self.split_tunnel.match_split_tun_usage_policy(conn),
                pm_endpoints::EpResult::Permitted | pm_endpoints::EpResult::NoMatch
            );
        if normal_split {
            pm_firewall::request_split_tunneling(conn, self.split_tunnel.as_ref())
        } else if let Some(byedpi_proxy) = self.byedpi_proxy_for_conn(conn) {
            let mut ctx = self.split_tunnel.await_request(conn, "", &byedpi_proxy)?;
            ctx.interface = "ByeDPI".to_string();
            conn.split_tun_context = Some(ctx);
            Ok(())
        } else {
            pm_firewall::request_split_tunneling(conn, self.split_tunnel.as_ref())
        }
    }

    fn update_ips_and_cnames(
        &self,
        query: &pm_resolver::Query,
        rr: &pm_resolver::RRCache,
        conn: &pm_network::Connection,
    ) {
        let profile = conn
            .process
            .as_ref()
            .and_then(|proc| self.profiles.layered_for(proc));
        pm_firewall::dns_filter::update_ips_and_cnames(
            &self.ip_info,
            profile.as_deref(),
            query,
            rr,
            conn,
        );
    }

    fn external_verdict(&self, conn: &pm_network::Connection) -> Option<ExternalVerdict> {
        // Protect internal ByeDPI loopback proxy ports from direct access by local apps,
        // and exempt active ByeDPI child egress so it works under strict block/prompt policies
        // (only connections already accepted by Portmaster are ever routed into ByeDPI).
        if !conn.inbound && conn.pid != self.own_pid {
            if let Some(entity) = conn.entity.as_ref() {
                if entity.ip.is_some_and(|ip| ip.is_loopback())
                    && entity.port > 0
                    && self.zapret.is_byedpi_port(entity.port)
                {
                    return Some(ExternalVerdict {
                        verdict: pm_network::Verdict::Block,
                        reason: "blocked direct access to internal ByeDPI proxy".into(),
                        skip_tunnel: true,
                    });
                }
            }
            if self.zapret.needs_local_proxy()
                && conn
                    .process
                    .as_ref()
                    .is_some_and(|p| is_active_zapret_pid(self.profiles.zapret_pids_slot(), p))
            {
                return Some(ExternalVerdict {
                    verdict: pm_network::Verdict::Accept,
                    reason: "internal ByeDPI proxy egress".into(),
                    skip_tunnel: true,
                });
            }
        }

        // Protect Xray control gRPC port unconditionally from other local PIDs, and
        // block internet-blocked / unidentified apps from bypassing blocks via the
        // local Xray SOCKS/HTTP proxy port (permitted apps like browsers may still use it).
        if !conn.inbound && conn.pid != self.own_pid {
            if let Some(entity) = conn.entity.as_ref() {
                if entity.ip.is_some_and(|ip| ip.is_loopback()) && entity.port > 0 {
                    let xray_active = self.profiles.xray_pid_slot().load(Ordering::Acquire) != 0
                        || (self.config.get_as_bool("spn/enable", false)()
                            && self.tunnel_adapter.is_ready());
                    if xray_active {
                        let inbound_port = self
                            .config
                            .get_as_int("xray/inboundPort", 1080)()
                            .clamp(0, i64::from(u16::MAX)) as u16;
                        let stats_port = self
                            .config
                            .get_as_int("xray/statsPort", 0)()
                            .clamp(0, i64::from(u16::MAX)) as u16;
                        if stats_port > 0 && entity.port == stats_port {
                            return Some(ExternalVerdict {
                                verdict: pm_network::Verdict::Block,
                                reason: "blocked direct access to internal Xray stats port".into(),
                                skip_tunnel: true,
                            });
                        }
                        let is_extra_node_port = self
                            .xray_node_ports
                            .read()
                            .ok()
                            .is_some_and(|ports| {
                                ports.values().any(|&p| p > 0 && p == entity.port)
                            });
                        if (inbound_port > 0 && entity.port == inbound_port) || is_extra_node_port {
                            let internet_blocked = match conn
                                .process
                                .as_ref()
                                .and_then(|proc| self.profiles.layered_for(proc))
                            {
                                None => true,
                                Some(layered) => {
                                    if layered.needs_update() {
                                        let id = layered.local_profile().id.clone();
                                        let _ = layered.update(|_| {
                                            self.profiles.store().get(&id).map_err(|e| e.to_string())
                                        });
                                    }
                                    layered.block_scope_internet()
                                        || layered.default_action()
                                            == pm_profile::DEFAULT_ACTION_BLOCK
                                }
                            };
                            if internet_blocked && !self.blocked_apps_via_vpn() {
                                return Some(ExternalVerdict {
                                    verdict: pm_network::Verdict::Block,
                                    reason: "blocked direct access to internal Xray proxy for blocked process".into(),
                                    skip_tunnel: true,
                                });
                            }
                        }
                    }
                }
            }
        }

        if !self.verdict_enabled.load(Ordering::SeqCst) {
            return None;
        }
        let decision = self.interop.verdict_handler(conn);
        if decision.is_undecided() {
            return None;
        }
        Some(ExternalVerdict {
            verdict: decision.verdict,
            reason: decision.reason,
            skip_tunnel: decision.skip_tunnel,
        })
    }

    fn remove_prompt(&self, conn: &SharedConnection) {
        conn.lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove_prompt();
    }

    /// Go `inspection.RunInspectors`, called from the packet verdict handler.
    fn run_inspectors(
        &self,
        conn: &mut pm_network::Connection,
        pkt: &dyn QueuedPacket,
    ) -> (pm_network::Verdict, bool) {
        self.inspectors.run_inspectors(conn, pkt)
    }
}

/// Bandwidth updates from the packet handler to netquery.
pub struct NetqueryBandwidth {
    db: Arc<pm_netquery::Database>,
}

impl NetqueryBandwidth {
    /// Creates the sink.
    pub fn new(db: Arc<pm_netquery::Database>) -> NetqueryBandwidth {
        NetqueryBandwidth { db }
    }
}

impl BandwidthSink for NetqueryBandwidth {
    fn update_bandwidth(
        &self,
        history_enabled: bool,
        _profile: &str,
        process_key: &str,
        conn_id: &str,
        bytes_received: u64,
        bytes_sent: u64,
    ) -> Result<(), String> {
        self.db
            .update_bandwidth(
                history_enabled,
                process_key,
                conn_id,
                bytes_received,
                bytes_sent,
                pm_database::now(),
            )
            .map_err(|error| error.to_string())
    }

    fn update_bandwidth_batch(
        &self,
        updates: &[(bool, String, String, String, u64, u64)],
    ) -> Result<(), String> {
        let borrowed: Vec<(bool, &str, &str, u64, u64)> = updates
            .iter()
            .map(|(h, _, pkey, cid, rx, tx)| (*h, pkey.as_str(), cid.as_str(), *rx, *tx))
            .collect();
        self.db
            .update_bandwidth_batch(&borrowed, pm_database::now())
            .map_err(|error| error.to_string())
    }
}

/// Dependencies of the firewall, supplied by the core service.
pub struct FirewallDeps<'a> {
    pub config: Arc<Config>,
    pub databases: Arc<pm_database::Databases>,
    pub runtime: &'a pm_runtime::Runtime,
    pub data_dir: std::path::PathBuf,
    /// Where binary updates (including portmaster-kext.sys) live. Go reads the
    /// driver from the binary updates directory, not the data directory.
    pub bin_dir: std::path::PathBuf,
    pub local_addr: std::net::SocketAddr,
    pub custom_lists: Arc<pm_intel::customlists::CustomListService>,
    pub filter_lists: Arc<pm_intel::FilterLists>,
    pub geoip: Arc<pm_geoip::GeoIp>,
    pub resolver: Arc<ResolverService>,
    pub profiles: Arc<CoreProfiles>,
    pub split_tunnel: Arc<SplitTunnelEnvAdapter>,
    pub tunnel_adapter: Arc<SplitTunnelEnvAdapter>,
    pub ip_info: Arc<IpInfoStore>,
    /// Compatibility module, wired to the self-check hooks.
    pub compat: Arc<pm_compat::Compat>,
    /// Interoperability module that may supply external verdicts.
    pub interop: Arc<pm_interop::Interop>,
    /// Lazily set by the interop module when it registers its verdict handler.
    pub verdict_enabled: Arc<AtomicBool>,
    /// Notification registry used to create interactive filter prompts.
    pub notifications: Arc<pm_notifications::Notifications>,
    /// Optional file for packet verdict metrics.
    pub packet_metrics_file: Option<std::path::PathBuf>,
    /// Shared map of per-app Xray/WireGuard node ID -> local inbound port.
    pub xray_node_ports: Arc<RwLock<HashMap<String, u16>>>,
    /// Zapret DPI bypass service.
    pub zapret: Arc<pm_zapret::Zapret>,
}

/// Everything the live firewall needs at runtime.
pub struct Firewall {
    pub env: Arc<CoreFirewallEnv>,
    pub profiles: Arc<CoreProfiles>,
    pub network: Arc<Network>,
    pub handler: Arc<PacketHandler>,
    pub analytics: Arc<AttemptAnalytics>,
    pub netquery: Arc<pm_netquery::Manager>,
    pub netquery_db: Arc<pm_netquery::Database>,
    pub conntrack: Arc<dyn ConntrackControl>,
    pub metrics: Arc<pm_firewall::PacketMetrics>,
    pub netstate: Arc<pm_netstate::NetState>,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    process_cache: Arc<ProcessCache>,
    ebpf: Arc<Mutex<Option<pm_interception::ebpf::EbpfGuard>>>,
    feed_cancel: CancellationToken,
    feed_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    pub cancel: Mutex<CancellationToken>,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    subscription: Mutex<Option<pm_database::Subscription>>,
    started: AtomicBool,
    metrics_enabled: bool,
    /// Windows kernel-extension backend (kept alive between start/stop).
    #[cfg(windows)]
    winkext: Mutex<Option<Arc<pm_winkext::Kext>>>,
    /// Location of the prebuilt driver `.sys` file. The Rust build never
    /// compiles the driver itself.
    #[cfg(windows)]
    winkext_path: std::path::PathBuf,
}

impl Firewall {
    /// Builds the firewall components, without touching the network stack.
    pub fn new(deps: FirewallDeps<'_>) -> anyhow::Result<Firewall> {
        let FirewallDeps {
            config,
            databases,
            runtime,
            data_dir,
            #[cfg(windows)]
            bin_dir,
            #[cfg(not(windows))]
            bin_dir: _,
            local_addr,
            custom_lists,
            filter_lists,
            geoip,
            resolver,
            profiles,
            split_tunnel,
            tunnel_adapter,
            ip_info,
            compat,
            interop,
            verdict_enabled,
            notifications,
            packet_metrics_file,
            xray_node_ports,
            zapret,
        } = deps;

        let custom_lists = ServiceCustomLists::new(custom_lists);
        let prompt_env = CorePromptEnv::new(
            Arc::clone(&config),
            Arc::clone(&notifications),
            Arc::clone(&profiles),
        );
        let env = Arc::new(CoreFirewallEnv::new(
            &config,
            local_addr,
            resolver,
            Arc::clone(&filter_lists),
            custom_lists,
            Arc::clone(&profiles),
            split_tunnel,
            tunnel_adapter,
            Arc::clone(&ip_info),
            compat,
            interop,
            verdict_enabled,
            prompt_env,
            xray_node_ports,
            zapret,
        ));

        let process_cache =
            ProcessCache::with_default_tag_handlers(ProcReader::new(pm_netstate::ProcFs::default()));
        profiles.set_process_cache(Arc::clone(&process_cache));
        let netstate = Arc::new(pm_netstate::NetState::system());
        let processes: Arc<dyn ProcessResolver> = Arc::new(SystemProcessResolver::new(
            Arc::clone(&process_cache),
            Arc::clone(&netstate),
        ));
        let lists = Arc::clone(&filter_lists);
        let geoip_for_entities = Arc::clone(&geoip);
        let network_env = Environment::new(
            processes,
            Arc::new(move || {
                pm_intel::Entity::new(Arc::clone(&lists), Arc::clone(&geoip_for_entities) as Arc<dyn pm_intel::LocationProvider>)
            }),
        )
        .with_profiles(profiles.clone() as Arc<dyn ProfileLookup>)
        .with_domains(Arc::new(pm_firewall::dns_filter::IpInfoDomains {
            store: Arc::clone(&env.ip_info),
        }) as Arc<dyn pm_network::DomainLookup>)
        .with_captive_portal(Arc::new(|| {
            pm_netenv::shared().captive_portal().map(|portal| {
                pm_network::CaptivePortal {
                    ip: portal.ip.unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED)),
                    domain: portal.domain,
                }
            })
        }));
        let network = Network::new(network_env);
        let voice_network = Arc::downgrade(&network);
        let own_pid = env.own_pid;
        env.zapret.autotune.set_voice_source(Box::new(move || {
            active_voice_flow(voice_network.upgrade()?.as_ref(), own_pid)
        }));
        pm_network::register_as_database(&network, &databases)
            .map_err(|error| anyhow::anyhow!("register network database: {error}"))?;

        let history_file = data_dir.join("databases/history.db");
        let db = Arc::new(
            pm_netquery::Database::open(&history_file)
                .map_err(|error| anyhow::anyhow!("open netquery database: {error}"))?,
        );
        let manager = Arc::new(
            pm_netquery::Manager::new(
                Arc::clone(&db),
                pm_netquery::PUSH_PREFIX,
                runtime.registry(),
            )
            .map_err(|error| anyhow::anyhow!("register netquery push: {error}"))?,
        );

        let analytics = Arc::new(AttemptAnalytics::new());
        let handler = Arc::new(
            PacketHandler::new(
                Arc::clone(&network),
                env.clone() as Arc<dyn PacketEnv>,
                Arc::clone(&profiles) as Arc<dyn LayeredProfileLookup>,
                Arc::new(pm_firewall::PreAuthPorts::new()),
                Arc::new(SystemConntrack::new()) as Arc<dyn ConntrackControl>,
            )
            .with_bandwidth_sink(Arc::new(NetqueryBandwidth::new(Arc::clone(&db))))
            .with_analytics(Arc::clone(&analytics))
            .with_executor(Arc::new(|job| {
                tokio::task::spawn_blocking(job);
            })),
        );

        Ok(Firewall {
            env,
            profiles: Arc::clone(&profiles),
            network,
            handler,
            analytics,
            netquery: manager,
            netquery_db: db,
            conntrack: Arc::new(SystemConntrack::new()),
            metrics: Arc::new(pm_firewall::PacketMetrics::new(
                packet_metrics_file
                    .clone()
                    .unwrap_or_else(|| data_dir.join("packet-metrics.txt")),
            )),
            metrics_enabled: packet_metrics_file.is_some(),
            netstate,
            process_cache,
            ebpf: Arc::new(Mutex::new(None)),
            feed_cancel: CancellationToken::new(),
            feed_task: Mutex::new(None),
            cancel: Mutex::new(CancellationToken::new()),
            tasks: Mutex::new(Vec::new()),
            #[cfg(windows)]
            winkext: Mutex::new(None),
            #[cfg(windows)]
            winkext_path: bin_dir.join("portmaster-kext.sys"),
            subscription: Mutex::new(Some(
                databases
                    .interface(pm_database::Options {
                        local: true,
                        internal: true,
                        ..pm_database::Options::default()
                    })
                    .subscribe(pm_database::Query::new("network:"))
                    .map_err(|error| anyhow::anyhow!("subscribe to network updates: {error}"))?,
            )),
            started: AtomicBool::new(false),
        })
    }

    fn take_subscription(&self) -> Option<pm_database::Subscription> {
        self.subscription
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
    }

    /// Returns whether the firewall is running.
    pub fn is_running(&self) -> bool {
        self.started.load(Ordering::SeqCst)
    }

    /// Flushes unmarked conntrack entries so routing changes apply to existing
    /// flows. Called after a successful resume.
    pub fn delete_unmarked(&self) -> std::io::Result<usize> {
        self.conntrack.delete_unmarked(self.env.ipv6_enabled())
    }

    #[cfg(windows)]
    fn clear_winkext_cache(&self) {
        let kext = self
            .winkext
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        if let Some(kext) = kext {
            if let Err(error) = kext.clear_cache() {
                tracing::debug!(%error, "filter: failed to clear windows kext verdict cache");
            }
        }
    }

    #[cfg(not(windows))]
    fn clear_winkext_cache(&self) {}

    /// Refreshes verdicts and OS interception state for a single local profile
    /// without disrupting conntrack entries of unrelated apps (e.g. Discord voice / games).
    pub fn reset_profile_verdicts(&self, source: &str, id: &str) {
        self.handler.reset_profile_connection_verdict(source, id);
        #[cfg(target_os = "linux")]
        {
            if let Ok(mut guard) = self.ebpf.lock() {
                if let Some(ref mut g) = *guard {
                    let ebpf_enabled = self
                        .env
                        .config
                        .get_as_bool(CFG_FILTER_EBPF_PREHANDSHAKE, true)();
                    if ebpf_enabled {
                        let blocked_comms = self.profiles.collect_ebpf_blocked_comms();
                        g.sync_blocked_comms(&blocked_comms);
                        let mut blocked_pids = Vec::new();
                        for proc in self.process_cache.all().values() {
                            if proc.pid <= 0 || proc.pid == self.env.own_pid {
                                continue;
                            }
                            if let Some(layered) = self.profiles.layered_profile(proc) {
                                if layered.block_scope_internet()
                                    && !layered.local_endpoints().is_set()
                                    && !layered.local_service_endpoints().is_set()
                                    && layered.spn_override() != Some(true)
                                {
                                    blocked_pids.push(proc.pid as u32);
                                }
                            }
                        }
                        g.sync_blocked_pids(&blocked_pids);
                        // Also refresh per-(PID, IP) block maps immediately so unblocking a
                        // profile never waits up to 2s for the next background poller tick.
                        let all_conns = self.network.get_all_connections();
                        let mut allowed_pid_ips = std::collections::HashSet::new();
                        let mut blocked_v4 = Vec::new();
                        let mut blocked_v6 = Vec::new();
                        for shared in &all_conns {
                            let Ok(conn) = shared.try_lock() else { continue };
                            if conn.internal || conn.inbound || conn.pid <= 0 {
                                continue;
                            }
                            let Some(ip) = conn
                                .entity
                                .as_ref()
                                .and_then(|e| e.ip)
                                .map(pm_network::canonical_ip)
                            else {
                                continue;
                            };
                            if matches!(
                                conn.verdict,
                                pm_network::Verdict::Accept
                                    | pm_network::Verdict::RerouteToTunnel
                                    | pm_network::Verdict::RerouteToSplitTun
                            ) {
                                allowed_pid_ips.insert((conn.pid as u32, ip));
                            }
                        }
                        for shared in &all_conns {
                            let Ok(conn) = shared.try_lock() else { continue };
                            if conn.internal || conn.inbound || conn.pid <= 0 {
                                continue;
                            }
                            if !matches!(
                                conn.verdict,
                                pm_network::Verdict::Block | pm_network::Verdict::Drop
                            ) {
                                continue;
                            }
                            let Some(entity) = conn.entity.as_ref() else { continue };
                            let Some(ip) = entity.ip.map(pm_network::canonical_ip) else {
                                continue;
                            };
                            let pid = conn.pid as u32;
                            if allowed_pid_ips.contains(&(pid, ip)) {
                                continue;
                            }
                            let raw_ip_or_rule_block = entity.domain.is_empty()
                                || conn.reason.option_key == "filter/blockInternet"
                                || conn.reason.option_key == "filter/endpoints";
                            if !raw_ip_or_rule_block {
                                continue;
                            }
                            match ip {
                                IpAddr::V4(v4) => blocked_v4.push((pid, v4)),
                                IpAddr::V6(v6) => blocked_v6.push((pid, v6)),
                            }
                        }
                        g.sync_blocked_v4(&blocked_v4);
                        g.sync_blocked_v6(&blocked_v6);
                        self.analytics.set_ebpf_status(true, g.status());
                    }
                }
            }
        }
        self.clear_winkext_cache();
    }

    /// Flushes Zapret and `AcceptAlways` conntrack entries (and Windows kext
    /// verdict cache) so updated Zapret slot routing takes effect on active flows
    /// without tearing down Xray VPN or split-tunnel conntrack entries.
    pub fn reset_zapret_flows(&self) {
        self.handler.reset_all_connection_verdicts();
        #[cfg(target_os = "linux")]
        {
            let ipv6 = self.env.ipv6_enabled();
            if let Err(error) = self.conntrack.delete_zapret_marked(ipv6) {
                tracing::warn!(%error, "filter: failed to delete zapret conntrack entries");
            }
        }
        self.clear_winkext_cache();
    }

    /// Re-evaluates all active connection verdicts and flushes marked (and
    /// optionally unmarked) OS conntrack / kext entries so routing changes apply live.
    pub fn reset_routing_flows(&self, include_unmarked: bool) {
        self.handler.reset_all_connection_verdicts();
        #[cfg(target_os = "linux")]
        {
            let ipv6 = self.env.ipv6_enabled();
            if let Err(error) = self.conntrack.delete_all_marked(ipv6) {
                tracing::warn!(%error, "filter: failed to delete marked conntrack entries");
            }
            if include_unmarked {
                if let Err(error) = self.conntrack.delete_unmarked(ipv6) {
                    tracing::warn!(%error, "filter: failed to delete unmarked conntrack entries");
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = include_unmarked;
        self.clear_winkext_cache();
    }

    /// Returns whether the current interception cancellation token is cancelled.
    pub fn is_cancelled(&self) -> bool {
        self.cancel
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_cancelled()
    }

    /// Installs iptables and starts the four nfqueue readers.
    ///
    /// Requires root/CAP_NET_ADMIN. When privileges are missing the firewall
    /// stays unstarted and a warning is logged; the rest of the core keeps
    /// working.
    /// Starts the netquery connection feed. Unlike packet interception this
    /// must run even when the filter is disabled or the process is not root,
    /// otherwise the UI sees no active applications or history rows.
    pub fn start_netquery_feed(&self) {
        let Some(mut subscription) = self.take_subscription() else {
            return;
        };
        let cancel = self.feed_cancel.clone();
        let manager = Arc::clone(&self.netquery);
        let network = Arc::clone(&self.network);
        let handle_feed = tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = cancel.cancelled() => return,
                    update = subscription.recv() => {
                        let Some(update) = update else { return };
                        // Subscription keys are `tree/<pid>/<scope>/<id>`,
                        // while the connection store is keyed by the bare id.
                        let Some(conn_id) = update.key.key.split('/').nth(3) else {
                            continue;
                        };
                        let Some(conn) = network.get_connection(conn_id) else {
                            continue;
                        };
                        let manager = Arc::clone(&manager);
                        if let Err(error) = tokio::task::spawn_blocking(move || manager.handle(&conn)).await {
                            tracing::error!(%error, "netquery: connection handler panicked");
                        }
                    }
                }
            }
        });
        *self
            .feed_task
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(handle_feed);
    }

    /// Stops the background netquery connection feed on full service shutdown.
    pub fn stop_netquery_feed(&self) {
        self.feed_cancel.cancel();
        if let Some(handle) = self
            .feed_task
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
        {
            handle.abort();
        }
    }

    #[cfg(target_os = "linux")]
    pub fn start(&self) -> anyhow::Result<()> {
        if !self.env.filter_enabled() {
            tracing::info!("filter: privacy filter is disabled");
            return Ok(());
        }
        if !is_root() {
            tracing::warn!("filter: not starting interception, root privileges are required");
            return Ok(());
        }
        if self.started.swap(true, Ordering::SeqCst) {
            return Ok(());
        }

        let cancel = {
            let mut guard = self.cancel.lock().unwrap_or_else(|error| error.into_inner());
            *guard = CancellationToken::new();
            guard.clone()
        };

        use pm_interception::iptables::{self, Cmd};
        if let Err(error) =
            iptables::activate(&Cmd::v4(), iptables::V4_RULES, iptables::ONCE, iptables::V4_CHAINS)
        {
            self.started.store(false, Ordering::SeqCst);
            return Err(anyhow::anyhow!("activate IPv4 iptables: {error}"));
        }
        let ipv6 = self.env.ipv6_enabled();
        if ipv6 {
            if let Err(error) = iptables::activate(
                &Cmd::v6(),
                iptables::V6_RULES,
                iptables::ONCE,
                iptables::V6_CHAINS,
            ) {
                self.started.store(false, Ordering::SeqCst);
                if let Err(deact_error) =
                    iptables::deactivate(&Cmd::v4(), iptables::ONCE, iptables::V4_CHAINS)
                {
                    tracing::warn!(%deact_error, "filter: failed to deactivate IPv4 iptables after IPv6 failure");
                }
                return Err(anyhow::anyhow!("activate IPv6 iptables: {error}"));
            }
        }

        // Enable kernel per-connection byte accounting so ctnetlink reports
        // UDP/ICMP and CONNMARK fast-tracked flow bytes (TCP also uses NETLINK_SOCK_DIAG).
        if let Err(error) = std::fs::write("/proc/sys/net/netfilter/nf_conntrack_acct", b"1\n") {
            tracing::warn!(%error, "filter: could not write nf_conntrack_acct=1; using NETLINK_SOCK_DIAG for TCP counters");
        }

        // Activation flushed the Portmaster chains, including the Zapret rules
        // inside them; restore those if Zapret is already running (resume).
        self.env.zapret.manager.reapply_iptables();

        // Like Go's activateNfqueueFirewall: drop stale verdict-marked entries
        // so old verdicts do not survive a restart. Errors are non-fatal.
        if let Err(error) = self.conntrack.delete_all_marked(ipv6) {
            tracing::warn!(%error, "filter: failed to delete marked conntrack entries");
        }
        // Delete unmarked conntrack entries when DNAT-based routing is active:
        // otherwise flows established before startup bypass Xray/split tunnel
        // until the application closes them. When neither feature is enabled,
        // keep the user's live connections intact.
        let routing_active = self.env.config.get_as_bool("spn/enable", false)()
            || self.env.config.get_as_bool("splittun/enable", false)();
        if routing_active {
            match self.conntrack.delete_unmarked(ipv6) {
                Ok(deleted) if deleted > 0 => {
                    tracing::info!(deleted, "filter: reset unmarked conntrack entries for rerouting");
                }
                Ok(_) => {}
                Err(error) => tracing::warn!(%error, "filter: failed to delete unmarked conntrack entries"),
            }
        }

        let (tx, mut rx) = mpsc::channel::<pm_interception::queue::QueuedPacket>(16384);
        let mut queues = Vec::new();
        let mut start_queue = |number: u16, inbound: bool| -> anyhow::Result<()> {
            match pm_interception::queue::start(number, inbound, tx.clone()) {
                Ok(handle) => {
                    queues.push(handle);
                    Ok(())
                }
                Err(error) => Err(anyhow::anyhow!("start nfqueue {number}: {error}")),
            }
        };
        let queue_res = (|| -> anyhow::Result<()> {
            start_queue(iptables::QUEUE_V4_OUT, false)?;
            start_queue(iptables::QUEUE_V4_IN, true)?;
            if ipv6 {
                start_queue(iptables::QUEUE_V6_OUT, false)?;
                start_queue(iptables::QUEUE_V6_IN, true)?;
            }
            Ok(())
        })();
        if let Err(error) = queue_res {
            drop(queues);
            if ipv6 {
                let _ = iptables::deactivate(&Cmd::v6(), iptables::ONCE, iptables::V6_CHAINS);
            }
            let _ = iptables::deactivate(&Cmd::v4(), iptables::ONCE, iptables::V4_CHAINS);
            self.started.store(false, Ordering::SeqCst);
            return Err(error);
        }
        drop(tx);

        let queue_numbers: Vec<u16> = queues.iter().map(|handle| handle.queue_number()).collect();
        tracing::info!(
            queues = ?queue_numbers,
            "filter: nfqueue interception started"
        );

        self.refresh_ebpf_attachment();

        let handler = Arc::clone(&self.handler);
        let cancel_dispatch = cancel.clone();
        let metrics = Arc::clone(&self.metrics);
        let dispatch = tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = cancel_dispatch.cancelled() => break,
                    packet = rx.recv() => {
                        let Some(packet) = packet else { break };
                        handler.dispatch(Box::new(
                            NfqPacket::new(packet).with_metrics(metrics.recorder()),
                        ));
                    }
                }
            }
        });

        let cancel_stop = cancel.clone();
        let stop = tokio::spawn(async move {
            cancel_stop.cancelled().await;
            for queue in queues {
                if let Err(error) = queue.stop().await {
                    tracing::warn!(%error, "filter: failed to stop nfqueue");
                }
            }
        });

        let metrics_writer = {
            let metrics = Arc::clone(&self.metrics);
            let cancel_metrics = cancel.clone();
            if self.metrics_enabled {
                match metrics.enable() {
                    Ok(()) => Some(tokio::spawn(async move { metrics.run(cancel_metrics).await })),
                    Err(error) => {
                        tracing::warn!(%error, "filter: failed to enable packet metrics");
                        None
                    }
                }
            } else {
                None
            }
        };

        // Like Go's `ensureJumpRulesAtTop`, move Portmaster's jump rules back
        // to position 1 a few times after startup: other services (Docker,
        // etc.) may have inserted ACCEPT rules above them, which would let
        // traffic bypass the filter. Cumulative delays 5s/10s/30s.
        let ensure_rules = {
            let cancel_rules = cancel.clone();
            tokio::spawn(async move {
                for delay in [5u64, 10, 30] {
                    let mut remaining = delay;
                    while remaining > 0 {
                        let step = remaining.min(5);
                        tokio::select! {
                            () = cancel_rules.cancelled() => return,
                            _ = tokio::time::sleep(Duration::from_secs(step)) => {}
                        }
                        remaining -= step;
                    }
                    ensure_jump_rules_at_top(ipv6);
                }
                // Periodic self-healing watchdog to recover if external firewalls (Docker/UFW) flush rules.
                let mut interval = tokio::time::interval(Duration::from_secs(60));
                loop {
                    tokio::select! {
                        () = cancel_rules.cancelled() => return,
                        _ = interval.tick() => {
                            ensure_jump_rules_at_top(ipv6);
                        }
                    }
                }
            })
        };

        let udp_cleaner = {
            let netstate = Arc::clone(&self.netstate);
            let network = Arc::clone(&self.network);
            let handler = Arc::clone(&self.handler);
            let cancel_cleaner = cancel.clone();
            tokio::spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_secs(10));
                loop {
                    tokio::select! {
                        () = cancel_cleaner.cancelled() => break,
                        _ = interval.tick() => {
                            netstate.clean_udp_states();
                            network.clean_connections();
                            handler.prune_handlers();
                        }
                    }
                }
            })
        };

        let bandwidth_tracker = {
            let network = Arc::clone(&self.network);
            let handler = Arc::clone(&self.handler);
            let netquery = Arc::clone(&self.netquery);
            let analytics = Arc::clone(&self.analytics);
            let ebpf = Arc::clone(&self.ebpf);
            let process_cache = Arc::clone(&self.process_cache);
            let profiles = Arc::clone(&self.profiles);
            let env = Arc::clone(&self.env);
            let poller = Arc::new(Mutex::new(BandwidthPoller::default()));
            let cancel_bw = cancel.clone();
            tokio::spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_secs(1));
                loop {
                    tokio::select! {
                        () = cancel_bw.cancelled() => break,
                        _ = interval.tick() => {
                            let network = Arc::clone(&network);
                            let handler = Arc::clone(&handler);
                            let netquery = Arc::clone(&netquery);
                            let analytics = Arc::clone(&analytics);
                            let ebpf = Arc::clone(&ebpf);
                            let process_cache = Arc::clone(&process_cache);
                            let profiles = Arc::clone(&profiles);
                            let env = Arc::clone(&env);
                            let poller = Arc::clone(&poller);
                            let _ = tokio::task::spawn_blocking(move || {
                                if let Ok(mut p) = poller.try_lock() {
                                    poll_linux_bandwidth(
                                        &mut p,
                                        &network,
                                        &handler,
                                        &netquery,
                                        &analytics,
                                        &ebpf,
                                        &process_cache,
                                        &profiles,
                                        &env,
                                        ipv6,
                                    );
                                }
                            })
                            .await;
                        }
                    }
                }
            })
        };

        let mut tasks = self
            .tasks
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        tasks.extend([dispatch, stop, ensure_rules, udp_cleaner, bandwidth_tracker]);
        if let Some(task) = metrics_writer {
            tasks.push(task);
        }
        Ok(())
    }

    /// Stops interception and restores the iptables state.
    #[cfg(target_os = "linux")]
    pub async fn stop(&self) -> anyhow::Result<()> {
        if !self.started.swap(false, Ordering::SeqCst) {
            return Ok(());
        }
        self.cancel
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .cancel();
        self.metrics.disable();
        self.detach_ebpf();
        let tasks: Vec<_> = std::mem::take(
            &mut *self.tasks.lock().unwrap_or_else(|error| error.into_inner()),
        );
        for task in tasks {
            task.abort();
        }
        use pm_interception::iptables::{self, Cmd};
        if let Err(error) = iptables::deactivate(&Cmd::v4(), iptables::ONCE, iptables::V4_CHAINS) {
            tracing::warn!(%error, "filter: failed to clean up IPv4 iptables");
        }
        if self.env.ipv6_enabled() {
            if let Err(error) = iptables::deactivate(&Cmd::v6(), iptables::ONCE, iptables::V6_CHAINS) {
                tracing::warn!(%error, "filter: failed to clean up IPv6 iptables");
            }
        }
        // Go `DeactivateNfqueueFirewall` also drops stale marked entries so
        // verdicts do not survive a pause/unclean shutdown.
        if let Err(error) = self.conntrack.delete_all_marked(self.env.ipv6_enabled()) {
            tracing::warn!(%error, "filter: failed to delete marked conntrack entries on stop");
        }
        Ok(())
    }

    /// Synchronous teardown used by `Service::shutdown()`.
    #[cfg(target_os = "linux")]
    pub fn stop_sync(&self) {
        if !self.started.swap(false, Ordering::SeqCst) {
            return;
        }
        self.cancel
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .cancel();
        self.metrics.disable();
        self.detach_ebpf();
        let tasks: Vec<_> = std::mem::take(
            &mut *self.tasks.lock().unwrap_or_else(|error| error.into_inner()),
        );
        for task in tasks {
            task.abort();
        }
        use pm_interception::iptables::{self, Cmd};
        if let Err(error) = iptables::deactivate(&Cmd::v4(), iptables::ONCE, iptables::V4_CHAINS) {
            tracing::warn!(%error, "filter: failed to clean up IPv4 iptables");
        }
        if self.env.ipv6_enabled() {
            if let Err(error) = iptables::deactivate(&Cmd::v6(), iptables::ONCE, iptables::V6_CHAINS) {
                tracing::warn!(%error, "filter: failed to clean up IPv6 iptables");
            }
        }
        if let Err(error) = self.conntrack.delete_all_marked(self.env.ipv6_enabled()) {
            tracing::warn!(%error, "filter: failed to delete marked conntrack entries on stop");
        }
    }

    /// Detaches any active Linux eBPF programs and updates analytics status.
    pub fn detach_ebpf(&self) {
        let mut guard = self.ebpf.lock().unwrap_or_else(|e| e.into_inner());
        let had = guard.take().is_some();
        let enabled = self
            .env
            .config
            .get_as_bool(CFG_FILTER_EBPF_PREHANDSHAKE, cfg!(target_os = "linux"))();
        self.analytics.set_ebpf_status(
            enabled,
            pm_interception::ebpf::EbpfStatus {
                active: false,
                mode: if cfg!(windows) {
                    "Windows WFP ALE (pre-handshake)".to_string()
                } else {
                    "NFQUEUE + conntrack".to_string()
                },
                hooks: Vec::new(),
                reason: if had {
                    Some("Detached".to_string())
                } else {
                    None
                },
                rules_synced: 0,
            },
        );
    }

    /// Attaches or detaches Linux cgroup v2 eBPF pre-handshake hooks based on config.
    pub fn refresh_ebpf_attachment(&self) {
        let enabled = self
            .env
            .config
            .get_as_bool(CFG_FILTER_EBPF_PREHANDSHAKE, cfg!(target_os = "linux"))();
        #[cfg(target_os = "linux")]
        {
            let mut guard = self.ebpf.lock().unwrap_or_else(|e| e.into_inner());
            if !enabled {
                if let Some(mut g) = guard.take() {
                    g.set_global_config(false, false, self.env.own_pid as u32, 0);
                    g.sync_blocked_pids(&[]);
                    g.sync_blocked_comms(&[]);
                    g.sync_blocked_v4(&[]);
                    g.sync_blocked_v6(&[]);
                }
                self.analytics.set_ebpf_status(
                    false,
                    pm_interception::ebpf::EbpfStatus {
                        active: false,
                        mode: "NFQUEUE + conntrack".to_string(),
                        hooks: Vec::new(),
                        reason: Some("Disabled by user setting".to_string()),
                        rules_synced: 0,
                    },
                );
                return;
            }
            if let Some(existing) = guard.as_ref() {
                existing.set_global_config(
                    true,
                    self.env.config.get_as_bool("filter/blockInternet", false)(),
                    self.env.own_pid as u32,
                    self.profiles.xray_pid.load(Ordering::Acquire),
                );
                self.analytics.set_ebpf_status(true, existing.status());
                return;
            }
            match pm_interception::ebpf::EbpfGuard::try_attach(
                "/sys/fs/cgroup",
                self.env.own_pid as u32,
            ) {
                Ok(attached) => {
                    let st = attached.status();
                    tracing::info!(hooks = ?st.hooks, "filter: eBPF cgroup pre-handshake guard attached");
                    self.analytics.set_ebpf_status(true, st);
                    *guard = Some(attached);
                }
                Err(reason) => {
                    tracing::info!(%reason, "filter: eBPF cgroup pre-handshake unavailable, using NFQUEUE + conntrack");
                    self.analytics.set_ebpf_status(
                        true,
                        pm_interception::ebpf::EbpfStatus {
                            active: false,
                            mode: "NFQUEUE + conntrack".to_string(),
                            hooks: Vec::new(),
                            reason: Some(reason),
                            rules_synced: 0,
                        },
                    );
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            self.analytics.set_ebpf_status(
                enabled,
                pm_interception::ebpf::EbpfStatus {
                    active: cfg!(windows) && self.started.load(Ordering::Relaxed),
                    mode: if cfg!(windows) {
                        "Windows WFP ALE (pre-handshake)".to_string()
                    } else {
                        "Unsupported".to_string()
                    },
                    hooks: if cfg!(windows) && self.started.load(Ordering::Relaxed) {
                        vec![
                            "FWPM_LAYER_ALE_AUTH_CONNECT_V4".to_string(),
                            "FWPM_LAYER_ALE_AUTH_CONNECT_V6".to_string(),
                        ]
                    } else {
                        Vec::new()
                    },
                    reason: None,
                    rules_synced: 0,
                },
            );
        }
    }

    /// Toggles eBPF pre-handshake interception at runtime and persists the config option.
    pub fn set_ebpf_enabled(&self, enabled: bool) -> Result<(), String> {
        self.env
            .config
            .set_config_option(
                CFG_FILTER_EBPF_PREHANDSHAKE,
                serde_json::Value::Bool(enabled),
            )
            .map_err(|e| e.to_string())?;
        self.refresh_ebpf_attachment();
        Ok(())
    }

    /// Resets in-memory analytics and any kernel eBPF counters.
    pub fn reset_analytics(&self) {
        self.analytics.reset();
        if let Ok(guard) = self.ebpf.lock() {
            if let Some(ref g) = *guard {
                g.reset_stats();
            }
        }
    }

    /// Starts interception through the Windows kernel extension and spawns the
    /// background verdict loop to handle intercepted packets.
    #[cfg(windows)]
    pub fn start(&self) -> anyhow::Result<()> {
        if !self.env.filter_enabled() {
            tracing::info!("filter: privacy filter is disabled");
            return Ok(());
        }
        if self.started.swap(true, Ordering::SeqCst) {
            return Ok(());
        }

        let cancel = {
            let mut guard = self.cancel.lock().unwrap_or_else(|error| error.into_inner());
            *guard = CancellationToken::new();
            guard.clone()
        };

        let mut kext = pm_winkext::Kext::new();
        kext.init(&self.winkext_path);
        match kext.start() {
            Ok(version) => {
                tracing::info!(
                    %version,
                    backend = ?kext.backend(),
                    "filter: windows kext driver started"
                );
            }
            Err(error) => {
                self.started.store(false, Ordering::SeqCst);
                return Err(anyhow::anyhow!("start windows kext: {error}"));
            }
        };

        let kext = Arc::new(kext);
        {
            let mut guard = self
                .winkext
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            *guard = Some(Arc::clone(&kext));
        }

        let handler = Arc::clone(&self.handler);
        let network = Arc::clone(&self.network);
        let netquery = Arc::clone(&self.netquery);
        let cancel_loop = cancel.clone();
        let kext_worker = Arc::clone(&kext);
        let metrics = Arc::clone(&self.metrics);
        let recorder = self.metrics_enabled.then(|| metrics.recorder());

        let loop_handle = {
            let analytics = Arc::clone(&self.analytics);
            self.refresh_ebpf_attachment();
            tokio::task::spawn_blocking(move || {
                windows_verdict_loop(
                    kext_worker,
                    handler,
                    network,
                    netquery,
                    analytics,
                    cancel_loop,
                    recorder,
                );
            })
        };

        let bw_poller = matches!(kext.backend(), Some(pm_winkext::Backend::V2)).then(|| {
            let kext_bw = Arc::clone(&kext);
            let cancel_bw = cancel.clone();
            tokio::spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_secs(2));
                loop {
                    tokio::select! {
                        () = cancel_bw.cancelled() => break,
                        _ = interval.tick() => {
                            let _ = kext_bw.send_bandwidth_stats_request();
                            let _ = kext_bw.send_log_request();
                        }
                    }
                }
            })
        });

        let clean_ended_worker = matches!(kext.backend(), Some(pm_winkext::Backend::V2)).then(|| {
            let kext_clean = Arc::clone(&kext);
            let cancel_clean = cancel.clone();
            tokio::spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_secs(30));
                loop {
                    tokio::select! {
                        () = cancel_clean.cancelled() => break,
                        _ = interval.tick() => {
                            let _ = kext_clean.send_clean_ended_connections();
                        }
                    }
                }
            })
        });

        let metrics_writer = {
            let metrics = Arc::clone(&self.metrics);
            let cancel_metrics = cancel.clone();
            if self.metrics_enabled {
                match metrics.enable() {
                    Ok(()) => Some(tokio::spawn(async move { metrics.run(cancel_metrics).await })),
                    Err(error) => {
                        tracing::warn!(%error, "filter: failed to enable packet metrics");
                        None
                    }
                }
            } else {
                None
            }
        };

        let udp_cleaner = {
            let netstate = Arc::clone(&self.netstate);
            let network = Arc::clone(&self.network);
            let handler = Arc::clone(&self.handler);
            let cancel_cleaner = cancel.clone();
            tokio::spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_secs(10));
                loop {
                    tokio::select! {
                        () = cancel_cleaner.cancelled() => break,
                        _ = interval.tick() => {
                            netstate.clean_udp_states();
                            network.clean_connections();
                            handler.prune_handlers();
                        }
                    }
                }
            })
        };

        let mut tasks = self
            .tasks
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        tasks.push(loop_handle);
        if let Some(bw_task) = bw_poller {
            tasks.push(bw_task);
        }
        if let Some(clean_task) = clean_ended_worker {
            tasks.push(clean_task);
        }
        if let Some(task) = metrics_writer {
            tasks.push(task);
        }
        tasks.push(udp_cleaner);

        Ok(())
    }

    /// Stops interception, shuts down the verdict loop, and removes the Windows driver service.
    #[cfg(windows)]
    pub async fn stop(&self) -> anyhow::Result<()> {
        let was_started = self.started.swap(false, Ordering::SeqCst);
        self.cancel
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .cancel();
        self.metrics.disable();
        let tasks: Vec<_> = std::mem::take(
            &mut *self.tasks.lock().unwrap_or_else(|error| error.into_inner()),
        );
        for task in tasks {
            task.abort();
        }

        let kext = {
            let mut guard = self
                .winkext
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            guard.take()
        };

        if let Some(kext) = kext {
            let _ = kext.shutdown();
            kext.cancel_io();
            let mut unwrapped = Arc::try_unwrap(kext);
            if unwrapped.is_err() {
                for _ in 0..50 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    match Arc::try_unwrap(unwrapped.unwrap_err()) {
                        Ok(k) => {
                            unwrapped = Ok(k);
                            break;
                        }
                        Err(k) => {
                            unwrapped = Err(k);
                        }
                    }
                }
            }
            match unwrapped {
                Ok(mut kext) => {
                    if let Err(error) = kext.stop() {
                        tracing::warn!(%error, "filter: failed to stop windows kext cleanly");
                    } else {
                        tracing::info!("filter: windows kext stopped and unhooked successfully");
                    }
                    let _ = pm_winkext::force_stop_driver();
                }
                Err(kext) => {
                    tracing::warn!("filter: kext Arc still referenced elsewhere, forcing shutdown");
                    let _ = kext.shutdown();
                    let _ = pm_winkext::force_stop_driver();
                }
            }
        } else {
            let _ = pm_winkext::force_stop_driver();
        }
        if !was_started {
            return Ok(());
        }
        Ok(())
    }

    /// Synchronous teardown used by `Service::shutdown()`.
    #[cfg(windows)]
    pub fn stop_sync(&self) {
        self.started.store(false, Ordering::SeqCst);
        self.cancel
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .cancel();
        self.metrics.disable();
        let tasks: Vec<_> = std::mem::take(
            &mut *self.tasks.lock().unwrap_or_else(|error| error.into_inner()),
        );
        for task in tasks {
            task.abort();
        }

        let kext = {
            let mut guard = self
                .winkext
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            guard.take()
        };

        if let Some(kext) = kext {
            let _ = kext.shutdown();
            kext.cancel_io();
            let mut unwrapped = Arc::try_unwrap(kext);
            if unwrapped.is_err() {
                for _ in 0..50 {
                    std::thread::sleep(Duration::from_millis(10));
                    match Arc::try_unwrap(unwrapped.unwrap_err()) {
                        Ok(k) => {
                            unwrapped = Ok(k);
                            break;
                        }
                        Err(k) => {
                            unwrapped = Err(k);
                        }
                    }
                }
            }
            match unwrapped {
                Ok(mut kext) => {
                    if let Err(error) = kext.stop() {
                        tracing::warn!(%error, "filter: failed to stop windows kext cleanly");
                    }
                    let _ = pm_winkext::force_stop_driver();
                }
                Err(kext) => {
                    tracing::warn!("filter: kext Arc still referenced elsewhere, forcing shutdown");
                    let _ = kext.shutdown();
                    let _ = pm_winkext::force_stop_driver();
                }
            }
        } else {
            let _ = pm_winkext::force_stop_driver();
        }
    }

    /// Non-Windows, non-Linux stub: native interception is not available.
    #[cfg(all(not(target_os = "linux"), not(windows)))]
    pub fn start(&self) -> anyhow::Result<()> {
        tracing::info!("filter: native interception is not available on this platform");
        Ok(())
    }

    /// Non-Windows, non-Linux stub: native interception is not available.
    #[cfg(all(not(target_os = "linux"), not(windows)))]
    pub async fn stop(&self) -> anyhow::Result<()> {
        Ok(())
    }

    /// Synchronous teardown stub for non-Linux, non-Windows platforms.
    #[cfg(all(not(target_os = "linux"), not(windows)))]
    pub fn stop_sync(&self) {}
}

#[cfg(target_os = "linux")]
type ConntrackKey = (u8, IpAddr, u16, IpAddr, u16);
#[cfg(target_os = "linux")]
type ConntrackBytes = (u64, u64);

#[cfg(target_os = "linux")]
#[derive(Default)]
struct BandwidthPoller {
    ct: Option<pm_interception::conntrack::Conntrack>,
    diag: Option<pm_interception::sockdiag::SockDiag>,
    ct_entries: Vec<pm_interception::conntrack::CounterEntry>,
    sock_entries: Vec<pm_interception::sockdiag::TcpCounter>,
    ct_table: std::collections::HashMap<ConntrackKey, ConntrackBytes>,
    blocked_ct_table: std::collections::HashMap<ConntrackKey, (u64, u64)>,
    prev_blocked_ct: std::collections::HashMap<ConntrackKey, (u64, u64)>,
    sock_table: std::collections::HashMap<(IpAddr, u16, IpAddr, u16), (u64, u64, u32)>,
    prev_retrans: std::collections::HashMap<(IpAddr, u16, IpAddr, u16), u32>,
    prev_ebpf: std::collections::HashMap<u32, pm_interception::ebpf::EbpfPidStats>,
    last_reset_epoch: u64,
    tick: u64,
    updates: Vec<BandwidthUpdate>,
    dirty: Vec<pm_network::SharedConnection>,
}

#[cfg(target_os = "linux")]
#[allow(clippy::too_many_arguments)]
fn poll_linux_bandwidth(
    p: &mut BandwidthPoller,
    network: &Network,
    handler: &PacketHandler,
    netquery: &pm_netquery::Manager,
    analytics: &AttemptAnalytics,
    ebpf: &Mutex<Option<pm_interception::ebpf::EbpfGuard>>,
    process_cache: &Arc<ProcessCache>,
    profiles: &CoreProfiles,
    env: &CoreFirewallEnv,
    ipv6: bool,
) {
    use pm_interception::conntrack::{Conntrack, Family};
    use pm_interception::marks::Mark;
    use pm_interception::sockdiag::SockDiag;
    use pm_network::canonical_ip;

    p.tick = p.tick.wrapping_add(1);
    let now_unix = pm_database::now();
    let cur_reset_epoch = analytics.reset_epoch();
    let epoch_changed = cur_reset_epoch != p.last_reset_epoch;
    if epoch_changed {
        p.last_reset_epoch = cur_reset_epoch;
        p.prev_blocked_ct.clear();
        p.prev_retrans.clear();
        p.prev_ebpf.clear();
    }

    if p.ct.is_none() {
        p.ct = Conntrack::open().ok();
    }
    if p.diag.is_none() {
        p.diag = SockDiag::open().ok();
    }

    let families = if ipv6 {
        &[Family::V4, Family::V6][..]
    } else {
        &[Family::V4][..]
    };

    p.ct_entries.clear();
    p.ct_table.clear();
    p.blocked_ct_table.clear();
    if let Some(ct) = p.ct.as_mut() {
        for &family in families {
            if ct.dump_counters_into(family, &mut p.ct_entries).is_err() {
                p.ct = None;
                break;
            }
        }
        for e in &p.ct_entries {
            let key = (
                e.orig.protocol,
                canonical_ip(e.orig.src),
                e.orig.src_port,
                canonical_ip(e.orig.dst),
                e.orig.dst_port,
            );
            let is_blocked_mark = matches!(
                e.mark,
                m if m == Mark::Block as u32
                    || m == Mark::Drop as u32
                    || m == Mark::BlockAlways as u32
                    || m == Mark::DropAlways as u32
            );
            if is_blocked_mark {
                p.blocked_ct_table
                    .insert(key, (e.orig_packets, e.orig_bytes));
                continue;
            }
            p.ct_table.insert(key, (e.orig_bytes, e.reply_bytes));
            if let Some(reply) = e.reply {
                p.ct_table
                    .entry((
                        reply.protocol,
                        canonical_ip(reply.dst),
                        reply.dst_port,
                        canonical_ip(reply.src),
                        reply.src_port,
                    ))
                    .or_insert((e.orig_bytes, e.reply_bytes));
            }
        }
    }

    p.sock_entries.clear();
    p.sock_table.clear();
    if let Some(diag) = p.diag.as_mut() {
        for &family in families {
            if diag.dump_tcp_counters_into(family, &mut p.sock_entries).is_err() {
                p.diag = None;
                break;
            }
        }
        for s in &p.sock_entries {
            let key = (
                canonical_ip(s.local),
                s.local_port,
                canonical_ip(s.remote),
                s.remote_port,
            );
            let slot = p.sock_table.entry(key).or_insert((0, 0, 0));
            slot.0 = slot.0.max(s.bytes_received);
            slot.1 = slot.1.max(s.bytes_sent);
            slot.2 = slot.2.max(s.retransmits);
        }
    }

    // Sync eBPF kernel rules & collect monotonic per-PID attempt/egress stats.
    let all_conns = network.get_all_connections();
    if let Ok(mut guard) = ebpf.lock() {
        if let Some(ref mut g) = *guard {
            let ebpf_enabled = env
                .config
                .get_as_bool(CFG_FILTER_EBPF_PREHANDSHAKE, true)();
            let global_block_internet = env.config.get_as_bool("filter/blockInternet", false)();
            let xray_pid = profiles.xray_pid.load(Ordering::Acquire);

            // Refresh per-PID / per-(PID, IP) block maps every 2 seconds.
            if p.tick % 2 == 1 {
                if ebpf_enabled {
                    let mut blocked_pids = Vec::new();
                    let mut has_allow_override = false;
                    let mut allowed_pid_ips = std::collections::HashSet::new();
                    let mut blocked_v4 = Vec::new();
                    let mut blocked_v6 = Vec::new();

                    for proc in process_cache.all().values() {
                        if proc.pid <= 0 || proc.pid == env.own_pid {
                            continue;
                        }
                        if let Some(layered) = profiles.layered_profile(proc) {
                            let has_override = layered.local_endpoints().is_set()
                                || layered.local_service_endpoints().is_set()
                                || layered.spn_override() == Some(true)
                                || !layered.block_scope_internet();
                            if global_block_internet && has_override {
                                has_allow_override = true;
                            }
                            if layered.block_scope_internet()
                                && !layered.local_endpoints().is_set()
                                && !layered.local_service_endpoints().is_set()
                                && layered.spn_override() != Some(true)
                            {
                                blocked_pids.push(proc.pid as u32);
                            }
                        }
                    }

                    g.set_global_config(
                        true,
                        global_block_internet && !has_allow_override,
                        env.own_pid as u32,
                        xray_pid,
                    );

                    for shared in &all_conns {
                        let Ok(conn) = shared.try_lock() else { continue };
                        if conn.internal || conn.inbound || conn.pid <= 0 {
                            continue;
                        }
                        let Some(ip) = conn.entity.as_ref().and_then(|e| e.ip).map(canonical_ip)
                        else {
                            continue;
                        };
                        if matches!(
                            conn.verdict,
                            pm_network::Verdict::Accept
                                | pm_network::Verdict::RerouteToTunnel
                                | pm_network::Verdict::RerouteToSplitTun
                        ) {
                            allowed_pid_ips.insert((conn.pid as u32, ip));
                        }
                    }

                    for shared in &all_conns {
                        let Ok(conn) = shared.try_lock() else { continue };
                        if conn.internal || conn.inbound || conn.pid <= 0 {
                            continue;
                        }
                        if !matches!(
                            conn.verdict,
                            pm_network::Verdict::Block | pm_network::Verdict::Drop
                        ) {
                            continue;
                        }
                        let Some(entity) = conn.entity.as_ref() else { continue };
                        let Some(ip) = entity.ip.map(canonical_ip) else { continue };
                        let pid = conn.pid as u32;
                        // Never pre-block a shared CDN IP that the same PID also has an allowed connection to.
                        if allowed_pid_ips.contains(&(pid, ip)) {
                            continue;
                        }
                        let raw_ip_or_rule_block = entity.domain.is_empty()
                            || conn.reason.option_key == "filter/blockInternet"
                            || conn.reason.option_key == "filter/endpoints";
                        if !raw_ip_or_rule_block {
                            continue;
                        }
                        match ip {
                            IpAddr::V4(v4) => blocked_v4.push((pid, v4)),
                            IpAddr::V6(v6) => blocked_v6.push((pid, v6)),
                        }
                    }

                    let blocked_comms = profiles.collect_ebpf_blocked_comms();
                    g.sync_blocked_pids(&blocked_pids);
                    g.sync_blocked_comms(&blocked_comms);
                    g.sync_blocked_v4(&blocked_v4);
                    g.sync_blocked_v6(&blocked_v6);
                } else {
                    g.set_global_config(false, false, env.own_pid as u32, xray_pid);
                    g.sync_blocked_pids(&[]);
                    g.sync_blocked_comms(&[]);
                    g.sync_blocked_v4(&[]);
                    g.sync_blocked_v6(&[]);
                }
                analytics.set_ebpf_status(ebpf_enabled, g.status());
            }

            let stats_now = g.snapshot_stats();
            if !epoch_changed {
                for (&pid, &cur) in &stats_now {
                    let prev = p.prev_ebpf.get(&pid).copied().unwrap_or_default();
                    let d_conn_att = cur.connect_attempts.saturating_sub(prev.connect_attempts);
                    let d_conn_blk = cur.connect_blocked.saturating_sub(prev.connect_blocked);
                    let d_send_att = cur.sendmsg_attempts.saturating_sub(prev.sendmsg_attempts);
                    let d_send_blk = cur.sendmsg_blocked.saturating_sub(prev.sendmsg_blocked);
                    let d_eg_blk_pkts = cur
                        .egress_blocked_packets
                        .saturating_sub(prev.egress_blocked_packets);
                    let d_eg_blk_bytes = cur
                        .egress_blocked_bytes
                        .saturating_sub(prev.egress_blocked_bytes);
                    if d_conn_att > 0
                        || d_conn_blk > 0
                        || d_send_att > 0
                        || d_send_blk > 0
                        || d_eg_blk_pkts > 0
                        || d_eg_blk_bytes > 0
                    {
                        let comm_hint = cur.comm_str();
                        let (pkey, pname, bpath) = resolve_pid_analytics_meta(
                            pid as i32,
                            &comm_hint,
                            process_cache,
                            profiles,
                        );
                        analytics.record_ebpf_delta(
                            now_unix,
                            &pkey,
                            &pname,
                            &bpath,
                            d_conn_att,
                            d_conn_blk,
                            d_send_att,
                            d_send_blk,
                            d_eg_blk_pkts,
                            d_eg_blk_bytes,
                        );
                    }
                }
            }
            p.prev_ebpf = stats_now;
        }
    }

    if p.ct_table.is_empty() && p.sock_table.is_empty() && p.blocked_ct_table.is_empty() {
        return;
    }

    p.updates.clear();
    p.dirty.clear();
    for shared in all_conns {
        let Ok(conn) = shared.try_lock() else {
            continue;
        };
        if conn.ended != 0 && now_unix.saturating_sub(conn.ended) > 20 {
            continue;
        }
        let (Some(local_ip), Some(entity)) = (conn.local_ip, conn.entity.as_ref()) else {
            continue;
        };
        let Some(remote_ip) = entity.ip else {
            continue;
        };
        let local_ip = canonical_ip(local_ip);
        let remote_ip = canonical_ip(remote_ip);
        let local_port = conn.local_port;
        let remote_port = entity.dst_port();
        let proto = conn.ip_protocol;
        let inbound = conn.inbound;
        let prev_rx = conn.bytes_received;
        let prev_tx = conn.bytes_sent;
        let profile_key = if !conn.process_context.profile.is_empty() {
            format!(
                "{}/{}",
                conn.process_context.source, conn.process_context.profile
            )
        } else {
            "local/unidentified".to_string()
        };
        let profile_name = if !conn.process_context.profile_name.is_empty() {
            conn.process_context.profile_name.clone()
        } else {
            conn.process_context.process_name.clone()
        };
        let binary_path = conn.process_context.binary_path.clone();
        let target = if !entity.domain.is_empty() {
            entity.domain.clone()
        } else {
            format!("{remote_ip}:{remote_port}")
        };

        let ct_key = if inbound {
            (proto, remote_ip, remote_port, local_ip, local_port)
        } else {
            (proto, local_ip, local_port, remote_ip, remote_port)
        };

        // Account extra outbound packets/bytes dropped on permanently-blocked conntrack flows.
        // Skip inbound unsolicited drops (e.g. Block Inbound on game/UDP ports) and allowed flows
        // whose tuple collided with a stale conntrack entry.
        if !inbound
            && !conn.internal
            && matches!(
                conn.verdict,
                pm_network::Verdict::Block | pm_network::Verdict::Drop
            )
        {
            if let Some(&(cur_pkts, cur_bytes)) = p.blocked_ct_table.get(&ct_key) {
                if let Some(&(prev_pkts, prev_bytes)) = p.prev_blocked_ct.get(&ct_key) {
                    let d_pkts = cur_pkts.saturating_sub(prev_pkts);
                    let d_bytes = cur_bytes.saturating_sub(prev_bytes);
                    if d_pkts > 0 || d_bytes > 0 {
                        analytics.record_blocked_flow_delta(
                            now_unix,
                            &profile_key,
                            &profile_name,
                            &binary_path,
                            &target,
                            d_pkts,
                            d_bytes,
                        );
                    }
                }
                // Baseline on first sight so pre-existing flows never dump stale history as a spike.
                p.prev_blocked_ct.insert(ct_key, (cur_pkts, cur_bytes));
                continue;
            }
        }

        let (ct_rx, ct_tx) = if !p.ct_table.is_empty() {
            if let Some(&(orig_bytes, reply_bytes)) = p.ct_table.get(&ct_key) {
                if inbound {
                    (orig_bytes, reply_bytes)
                } else {
                    (reply_bytes, orig_bytes)
                }
            } else {
                (0, 0)
            }
        } else {
            (0, 0)
        };

        let (sock_rx, sock_tx, sock_retrans) = if proto == 6 && !p.sock_table.is_empty() {
            p.sock_table
                .get(&(local_ip, local_port, remote_ip, remote_port))
                .copied()
                .unwrap_or((0, 0, 0))
        } else {
            (0, 0, 0)
        };

        if proto == 6 && sock_retrans > 0 {
            let skey = (local_ip, local_port, remote_ip, remote_port);
            if let Some(&prev_r) = p.prev_retrans.get(&skey) {
                let delta_r = sock_retrans.saturating_sub(prev_r);
                if delta_r > 0 && !conn.internal {
                    analytics.record_retransmits(
                        now_unix,
                        &profile_key,
                        &profile_name,
                        &binary_path,
                        u64::from(delta_r),
                    );
                }
            }
            p.prev_retrans.insert(skey, sock_retrans);
        }

        let bytes_received = ct_rx.max(sock_rx);
        let bytes_sent = ct_tx.max(sock_tx);
        if bytes_received <= prev_rx && bytes_sent <= prev_tx {
            continue;
        }
        let d_rx = bytes_received.saturating_sub(prev_rx);
        let d_tx = bytes_sent.saturating_sub(prev_tx);
        let is_internal = conn.internal;
        let conn_id = conn.id.clone();
        drop(conn);

        if !is_internal {
            analytics.record_allowed_bandwidth(
                now_unix,
                &profile_key,
                &profile_name,
                &binary_path,
                d_rx,
                d_tx,
            );
        }

        p.updates.push(BandwidthUpdate {
            conn_id,
            bytes_received,
            bytes_sent,
            method: BandwidthMethod::Absolute,
        });
        p.dirty.push(shared);
    }

    // Periodically prune closed flow entries from delta caches.
    if p.tick % 60 == 0 {
        p.prev_blocked_ct
            .retain(|k, _| p.blocked_ct_table.contains_key(k));
        p.prev_retrans.retain(|k, _| p.sock_table.contains_key(k));
    }

    if !p.updates.is_empty() {
        handler.update_bandwidth_batch(&p.updates);
        for shared in &p.dirty {
            netquery.push_connection(shared);
        }
    }
}

#[cfg(target_os = "linux")]
fn resolve_pid_analytics_meta(
    pid: i32,
    comm_hint: &str,
    process_cache: &Arc<ProcessCache>,
    profiles: &CoreProfiles,
) -> (String, String, String) {
    if let Ok(proc) = process_cache.get_or_find(pid) {
        if let Some(layered) = profiles.layered_profile(&proc) {
            let local = layered.local_profile();
            let key = format!("{}/{}", local.source, local.id);
            let name = if local.name.is_empty() {
                proc.name.clone()
            } else {
                local.name.clone()
            };
            return (key, name, proc.path.clone());
        }
        return (
            format!("local/pid-{pid}"),
            proc.name.clone(),
            proc.path.clone(),
        );
    }
    let comm = if !comm_hint.trim().is_empty() {
        comm_hint.trim().to_string()
    } else {
        std::fs::read_to_string(format!("/proc/{pid}/comm"))
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| format!("PID {pid}"))
    };
    if let Some(found) = profiles.find_profile_by_comm(&comm) {
        return found;
    }
    let exe = std::fs::read_link(format!("/proc/{pid}/exe"))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    (format!("local/comm-{}", comm.to_lowercase()), comm, exe)
}

#[cfg(target_os = "linux")]
fn is_root() -> bool {
    nix::unistd::geteuid().is_root()
}

/// Moves Portmaster's iptables jump rules back to the top of their chains if
/// another service inserted rules above them. Go `ensureJumpRulesAtTop`.
#[cfg(target_os = "linux")]
fn ensure_jump_rules_at_top(ipv6: bool) {
    use pm_interception::iptables::{self, Cmd};
    let mut moved = Vec::new();
    match iptables::reinsert_displaced(&Cmd::v4(), iptables::ONCE) {
        Ok(rules) => moved.extend(rules),
        Err(error) => tracing::warn!(%error, "filter: failed to reinsert IPv4 jump rules"),
    }
    if ipv6 {
        match iptables::reinsert_displaced(&Cmd::v6(), iptables::ONCE) {
            Ok(rules) => moved.extend(rules),
            Err(error) => tracing::warn!(%error, "filter: failed to reinsert IPv6 jump rules"),
        }
    }
    if !moved.is_empty() {
        tracing::warn!(
            rules = ?moved,
            "filter: reinserted displaced iptables jump rules at top of chains"
        );
    }
}

#[cfg(any(windows, test))]
fn win_packet_payload_layout(
    protocol: u8,
    payload_layer: u8,
    raw: &[u8],
) -> (Option<usize>, pm_firewall::packet::IcmpType) {
    if raw.is_empty() {
        return (None, pm_firewall::packet::IcmpType::NoLayer);
    }
    match payload_layer {
        3 => {
            let offset = pm_interception::packet::parse_layer3(raw)
                .ok()
                .and_then(|p| p.payload_offset);
            let icmp = pm_interception::packet::icmp_type(raw).map_or(
                pm_firewall::packet::IcmpType::NoLayer,
                pm_firewall::packet::IcmpType::Type,
            );
            (offset, icmp)
        }
        4 => {
            let offset = pm_interception::packet::parse_layer4_payload_offset(protocol, raw);
            let icmp = pm_interception::packet::icmp_type_layer4(protocol, raw).map_or(
                pm_firewall::packet::IcmpType::NoLayer,
                pm_firewall::packet::IcmpType::Type,
            );
            (offset, icmp)
        }
        _ => (None, pm_firewall::packet::IcmpType::NoLayer),
    }
}

#[cfg(windows)]
struct WinPacket {
    info: pm_network::PacketInfo,
    raw: Vec<u8>,
    payload_layer: u8,
    payload_offset: Option<usize>,
    cached_icmp: pm_firewall::packet::IcmpType,
    id: u64,
    info_only: bool,
    fast_tracked: bool,
    kext: Arc<pm_winkext::Kext>,
    verdict_set: AtomicBool,
    started: std::time::Instant,
    started_unix_nanos: i64,
    metrics: Option<pm_firewall::packet::VerdictRecorder>,
}

#[cfg(windows)]
impl WinPacket {
    #[allow(clippy::too_many_arguments)]
    fn new(
        info: pm_network::PacketInfo,
        raw: Vec<u8>,
        payload_layer: u8,
        id: u64,
        info_only: bool,
        fast_tracked: bool,
        kext: Arc<pm_winkext::Kext>,
        metrics: Option<pm_firewall::packet::VerdictRecorder>,
    ) -> Self {
        let (payload_offset, cached_icmp) =
            win_packet_payload_layout(info.protocol, payload_layer, &raw);
        Self {
            info,
            raw,
            payload_layer,
            payload_offset,
            cached_icmp,
            id,
            info_only,
            fast_tracked,
            kext,
            verdict_set: AtomicBool::new(false),
            started: std::time::Instant::now(),
            started_unix_nanos: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |e| e.as_nanos().min(i64::MAX as u128) as i64),
            metrics,
        }
    }
}

#[cfg(windows)]
impl pm_firewall::packet::QueuedPacket for WinPacket {
    fn info(&self) -> &pm_network::PacketInfo {
        &self.info
    }

    fn info_only(&self) -> bool {
        self.info_only
    }

    fn fast_tracked_by_integration(&self) -> bool {
        self.fast_tracked
    }

    fn verdict_set(&self) -> bool {
        self.verdict_set.load(Ordering::Acquire)
    }

    fn payload(&self) -> Option<&[u8]> {
        self.payload_offset.and_then(|off| self.raw.get(off..))
    }

    fn raw(&self) -> &[u8] {
        if self.payload_layer == 3 {
            &self.raw
        } else {
            &[]
        }
    }

    fn is_pre_handshake_hook(&self) -> bool {
        !self.info_only && !self.fast_tracked
    }

    fn icmp_type(&self) -> pm_firewall::packet::IcmpType {
        self.cached_icmp
    }

    fn set_verdict(&self, verdict: pm_interception::Verdict) -> Result<(), pm_firewall::packet::VerdictError> {
        if self.verdict_set.swap(true, Ordering::AcqRel) {
            return Err(pm_firewall::packet::VerdictError::AlreadySet);
        }

        if self.info_only || self.fast_tracked || self.id == 0 {
            return Ok(());
        }

        let kext_verdict = match verdict {
            pm_interception::Verdict::Accept => pm_winkext::KextVerdict::Accept,
            pm_interception::Verdict::PermanentAccept
            | pm_interception::Verdict::PermanentAcceptFinal
            | pm_interception::Verdict::PermanentAcceptZapret(_) => {
                pm_winkext::KextVerdict::PermanentAccept
            }
            pm_interception::Verdict::Block => pm_winkext::KextVerdict::Block,
            pm_interception::Verdict::PermanentBlock => pm_winkext::KextVerdict::PermanentBlock,
            pm_interception::Verdict::Drop => pm_winkext::KextVerdict::Drop,
            pm_interception::Verdict::PermanentDrop => pm_winkext::KextVerdict::PermanentDrop,
            pm_interception::Verdict::RerouteToNameserver => pm_winkext::KextVerdict::RerouteToNameserver,
            pm_interception::Verdict::RerouteToTunnel => pm_winkext::KextVerdict::RerouteToTunnel,
            pm_interception::Verdict::RerouteToSplitTun => pm_winkext::KextVerdict::RerouteToSplitTun,
        };

        if let Err(error) = self.kext.set_verdict(self.id, kext_verdict) {
            tracing::warn!(id = self.id, ?kext_verdict, %error, "kext: failed to apply verdict");
        }

        if let Some(recorder) = &self.metrics {
            recorder(
                self.started_unix_nanos,
                self.started.elapsed(),
                &format!("{verdict:?}"),
            );
        }

        Ok(())
    }
}

#[cfg(windows)]
impl Drop for WinPacket {
    fn drop(&mut self) {
        if !self.info_only
            && !self.fast_tracked
            && self.id != 0
            && !self.verdict_set.load(Ordering::Acquire)
        {
            let _ = self.set_verdict(pm_interception::Verdict::Block);
        }
    }
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn end_windows_connection(
    network: &Network,
    netquery: &pm_netquery::Manager,
    protocol: u8,
    local_ip: IpAddr,
    local_port: u16,
    remote_ip: IpAddr,
    remote_port: u16,
    inbound: bool,
) {
    let primary_id = pm_network::create_connection_id(
        protocol,
        Some(local_ip),
        local_port,
        Some(remote_ip),
        remote_port,
        inbound,
    );
    let shared = network.get_connection(&primary_id).or_else(|| {
        let fallback_id = pm_network::create_connection_id(
            protocol,
            Some(local_ip),
            local_port,
            Some(remote_ip),
            remote_port,
            !inbound,
        );
        network.get_connection(&fallback_id)
    });
    if let Some(shared) = shared {
        let mut conn = shared.lock().unwrap_or_else(|e| e.into_inner());
        if conn.ended == 0 {
            conn.ended = pm_database::now();
            network.save_locked(&shared, &mut conn);
            drop(conn);
            netquery.push_connection(&shared);
        }
    }
}

#[cfg(windows)]
fn lookup_windows_connection(
    network: &Network,
    protocol: u8,
    local_ip: IpAddr,
    local_port: u16,
    remote_ip: IpAddr,
    remote_port: u16,
) -> Option<(String, SharedConnection)> {
    for inbound in [false, true] {
        let conn_id = pm_network::create_connection_id(
            protocol,
            Some(local_ip),
            local_port,
            Some(remote_ip),
            remote_port,
            inbound,
        );
        if let Some(shared) = network.get_connection(&conn_id) {
            return Some((conn_id, shared));
        }
    }
    None
}

#[cfg(windows)]
fn handle_windows_bandwidth_stats(
    network: &Network,
    handler: &PacketHandler,
    netquery: &pm_netquery::Manager,
    analytics: &AttemptAnalytics,
    stats: &pm_winkext::BandwidthStatsArray,
) {
    let now_unix = pm_database::now();
    let mut updates = Vec::with_capacity(stats.values_v4.len() + stats.values_v6.len());
    let mut dirty = Vec::with_capacity(stats.values_v4.len() + stats.values_v6.len());
    for v in &stats.values_v4 {
        if v.received_bytes == 0 && v.transmitted_bytes == 0 {
            continue;
        }
        if let Some((conn_id, shared)) = lookup_windows_connection(
            network,
            stats.protocol,
            IpAddr::V4(v.local_ip.into()),
            v.local_port,
            IpAddr::V4(v.remote_ip.into()),
            v.remote_port,
        ) {
            if let Ok(conn) = shared.try_lock() {
                if !conn.internal {
                    let pkey = format!("{}/{}", conn.process_context.source, conn.process_context.profile);
                    analytics.record_allowed_bandwidth(
                        now_unix,
                        &pkey,
                        &conn.process_context.profile_name,
                        &conn.process_context.binary_path,
                        v.received_bytes,
                        v.transmitted_bytes,
                    );
                }
            }
            updates.push(BandwidthUpdate {
                conn_id,
                bytes_received: v.received_bytes,
                bytes_sent: v.transmitted_bytes,
                method: BandwidthMethod::Additive,
            });
            dirty.push(shared);
        }
    }
    for v in &stats.values_v6 {
        if v.received_bytes == 0 && v.transmitted_bytes == 0 {
            continue;
        }
        if let Some((conn_id, shared)) = lookup_windows_connection(
            network,
            stats.protocol,
            IpAddr::V6(v.local_ip.into()),
            v.local_port,
            IpAddr::V6(v.remote_ip.into()),
            v.remote_port,
        ) {
            if let Ok(conn) = shared.try_lock() {
                if !conn.internal {
                    let pkey = format!("{}/{}", conn.process_context.source, conn.process_context.profile);
                    analytics.record_allowed_bandwidth(
                        now_unix,
                        &pkey,
                        &conn.process_context.profile_name,
                        &conn.process_context.binary_path,
                        v.received_bytes,
                        v.transmitted_bytes,
                    );
                }
            }
            updates.push(BandwidthUpdate {
                conn_id,
                bytes_received: v.received_bytes,
                bytes_sent: v.transmitted_bytes,
                method: BandwidthMethod::Additive,
            });
            dirty.push(shared);
        }
    }
    if !updates.is_empty() {
        handler.update_bandwidth_batch(&updates);
        for shared in &dirty {
            netquery.push_connection(shared);
        }
    }
}

#[cfg(windows)]
fn windows_verdict_loop(
    kext: Arc<pm_winkext::Kext>,
    handler: Arc<PacketHandler>,
    network: Arc<Network>,
    netquery: Arc<pm_netquery::Manager>,
    analytics: Arc<AttemptAnalytics>,
    cancel: CancellationToken,
    recorder: Option<pm_firewall::packet::VerdictRecorder>,
) {
    tracing::info!("filter: starting windows verdict processing loop");
    let is_v2 = matches!(kext.backend(), Some(pm_winkext::Backend::V2));
    let mut consecutive_errors: u32 = 0;
    let mut err_backoff = Duration::from_millis(50);

    while !cancel.is_cancelled() {
        if is_v2 {
            let res = kext.recv_info();
            if matches!(res, Ok(Some(_))) {
                consecutive_errors = 0;
                err_backoff = Duration::from_millis(50);
            }
            match res {
                Ok(Some(pm_winkext::Info::ConnectionV4(conn))) => {
                    let inbound = conn.direction > 0;
                    let (src, dst) = if inbound {
                        (IpAddr::V4(conn.remote_ip.into()), IpAddr::V4(conn.local_ip.into()))
                    } else {
                        (IpAddr::V4(conn.local_ip.into()), IpAddr::V4(conn.remote_ip.into()))
                    };
                    let (src_port, dst_port) = if inbound {
                        (conn.remote_port, conn.local_port)
                    } else {
                        (conn.local_port, conn.remote_port)
                    };
                    let pid = if conn.process_id == 0 {
                        pm_netstate::UNDEFINED_PROCESS_ID
                    } else {
                        conn.process_id as i32
                    };
                    let mut info = pm_network::PacketInfo::new(conn.protocol, src, src_port, dst, dst_port, inbound);
                    info.pid = pid;

                    let packet = WinPacket::new(
                        info,
                        conn.payload,
                        conn.payload_layer,
                        conn.id,
                        false,
                        false,
                        Arc::clone(&kext),
                        recorder.clone(),
                    );

                    handler.dispatch(Box::new(packet));
                }
                Ok(Some(pm_winkext::Info::ConnectionV6(conn))) => {
                    let inbound = conn.direction > 0;
                    let (src, dst) = if inbound {
                        (IpAddr::V6(conn.remote_ip.into()), IpAddr::V6(conn.local_ip.into()))
                    } else {
                        (IpAddr::V6(conn.local_ip.into()), IpAddr::V6(conn.remote_ip.into()))
                    };
                    let (src_port, dst_port) = if inbound {
                        (conn.remote_port, conn.local_port)
                    } else {
                        (conn.local_port, conn.remote_port)
                    };
                    let pid = if conn.process_id == 0 {
                        pm_netstate::UNDEFINED_PROCESS_ID
                    } else {
                        conn.process_id as i32
                    };
                    let mut info = pm_network::PacketInfo::new(conn.protocol, src, src_port, dst, dst_port, inbound);
                    info.pid = pid;

                    let packet = WinPacket::new(
                        info,
                        conn.payload,
                        conn.payload_layer,
                        conn.id,
                        false,
                        false,
                        Arc::clone(&kext),
                        recorder.clone(),
                    );

                    handler.dispatch(Box::new(packet));
                }
                Ok(Some(pm_winkext::Info::LogLine(line))) => match line.severity {
                    1 => tracing::trace!(line = %line.line, "kext"),
                    2 => tracing::debug!(line = %line.line, "kext"),
                    3 => tracing::info!(line = %line.line, "kext"),
                    4 => tracing::warn!(line = %line.line, "kext"),
                    5 | 6 => tracing::error!(line = %line.line, "kext"),
                    _ => tracing::debug!(severity = line.severity, line = %line.line, "kext"),
                },
                Ok(Some(pm_winkext::Info::ConnectionEndV4(end))) => {
                    end_windows_connection(
                        &network,
                        &netquery,
                        end.protocol,
                        IpAddr::V4(end.local_ip.into()),
                        end.local_port,
                        IpAddr::V4(end.remote_ip.into()),
                        end.remote_port,
                        end.direction > 0,
                    );
                }
                Ok(Some(pm_winkext::Info::ConnectionEndV6(end))) => {
                    end_windows_connection(
                        &network,
                        &netquery,
                        end.protocol,
                        IpAddr::V6(end.local_ip.into()),
                        end.local_port,
                        IpAddr::V6(end.remote_ip.into()),
                        end.remote_port,
                        end.direction > 0,
                    );
                }
                Ok(Some(pm_winkext::Info::BandwidthStats(stats))) => {
                    handle_windows_bandwidth_stats(&network, &handler, &netquery, &analytics, &stats);
                }
                Ok(None) => {
                    tracing::info!("filter: windows kext connection closed");
                    break;
                }
                Err(pm_winkext::Error::Io(ref err)) if err.kind() == std::io::ErrorKind::TimedOut => {
                    continue;
                }
                Err(error) => {
                    if cancel.is_cancelled() {
                        break;
                    }
                    consecutive_errors = consecutive_errors.saturating_add(1);
                    if consecutive_errors == 1 || consecutive_errors == 10 || consecutive_errors % 100 == 0 {
                        tracing::warn!(%error, consecutive_errors, backoff_ms = err_backoff.as_millis(), "filter: windows kext read error");
                    }
                    std::thread::sleep(err_backoff);
                    err_backoff = (err_backoff * 2).min(Duration::from_secs(5));
                }
            }
        } else {
            // v1 ioctl backend
            let res = kext.recv_verdict_request();
            if matches!(res, Ok(Some(_))) {
                consecutive_errors = 0;
                err_backoff = Duration::from_millis(50);
            }
            match res {
                Ok(Some(req)) => {
                    let inbound = req.direction > 0;
                    let (src, dst) = if req.ip_v6 == 1 {
                        let mut l = [0u8; 16];
                        for (i, part) in req.local_ip.iter().enumerate() {
                            l[i * 4..(i + 1) * 4].copy_from_slice(&part.to_be_bytes());
                        }
                        let mut r = [0u8; 16];
                        for (i, part) in req.remote_ip.iter().enumerate() {
                            r[i * 4..(i + 1) * 4].copy_from_slice(&part.to_be_bytes());
                        }
                        if inbound {
                            (IpAddr::V6(r.into()), IpAddr::V6(l.into()))
                        } else {
                            (IpAddr::V6(l.into()), IpAddr::V6(r.into()))
                        }
                    } else {
                        let l = req.local_ip[0].to_be_bytes();
                        let r = req.remote_ip[0].to_be_bytes();
                        if inbound {
                            (IpAddr::V4(r.into()), IpAddr::V4(l.into()))
                        } else {
                            (IpAddr::V4(l.into()), IpAddr::V4(r.into()))
                        }
                    };
                    let (src_port, dst_port) = if inbound {
                        (req.remote_port, req.local_port)
                    } else {
                        (req.local_port, req.remote_port)
                    };
                    let pid = if req.pid == 0 {
                        pm_netstate::UNDEFINED_PROCESS_ID
                    } else {
                        req.pid as i32
                    };
                    let mut info = pm_network::PacketInfo::new(req.protocol, src, src_port, dst, dst_port, inbound);
                    info.pid = pid;

                    let raw = if req.packet_size > 0 && !req.info_only() {
                        kext.get_payload(req.id, req.packet_size).unwrap_or_default()
                    } else {
                        Vec::new()
                    };

                    let packet = WinPacket::new(
                        info,
                        raw,
                        3,
                        req.id as u64,
                        req.info_only(),
                        req.fast_tracked_by_integration(),
                        Arc::clone(&kext),
                        recorder.clone(),
                    );

                    handler.dispatch(Box::new(packet));
                }
                Ok(None) => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => {
                    if cancel.is_cancelled() {
                        break;
                    }
                    consecutive_errors = consecutive_errors.saturating_add(1);
                    if consecutive_errors == 1 || consecutive_errors == 10 || consecutive_errors % 100 == 0 {
                        tracing::warn!(%error, consecutive_errors, backoff_ms = err_backoff.as_millis(), "filter: windows kext v1 read error");
                    }
                    std::thread::sleep(err_backoff);
                    err_backoff = (err_backoff * 2).min(Duration::from_secs(5));
                }
            }
        }
    }
    tracing::info!("filter: windows verdict processing loop stopped");
}

#[cfg(test)]
mod tests {
    #[test]
    fn voice_recognizes_vesktop_even_without_dns_or_process_handle() {
        let mut conn = pm_network::Connection::default();
        conn.process_context.profile_name = "Vesktop".to_string();
        assert!(super::is_voice_client(&conn, ""));
        conn.process_context.profile_name.clear();
        conn.process_context.binary_path = r"C:\Discord\DiscordCanary.exe".to_string();
        assert!(super::is_voice_client(&conn, ""));
        conn.process_context.binary_path = "/usr/bin/chromium".to_string();
        assert!(!super::is_voice_client(&conn, "notdiscord.media."));
        assert!(super::is_voice_client(&conn, "rotterdam123.discord.media."));
    }

    use super::*;

    #[test]
    fn firewall_cancellation_token_resets_on_start() {
        let cancel = Mutex::new(CancellationToken::new());
        assert!(!cancel.lock().unwrap().is_cancelled());

        // stop() cancels the token
        cancel.lock().unwrap().cancel();
        assert!(cancel.lock().unwrap().is_cancelled());

        // start() must recreate the token so restart does not immediately abort tasks
        {
            let mut guard = cancel.lock().unwrap();
            *guard = CancellationToken::new();
        }
        assert!(!cancel.lock().unwrap().is_cancelled());
    }

    #[test]
    fn core_profiles_layered_cache_is_bounded() {
        let config = Config::new();
        pm_profile::options::register_options(&config).unwrap();
        let global = Arc::new(GlobalProfileConfig::new(&config));
        let databases = Arc::new(pm_database::Databases::without_disk());
        databases.register_injected("core", "core").unwrap();
        databases
            .inject("core", Box::new(pm_database::MemoryStorage::new()))
            .unwrap();
        let store = ProfileStore::new(databases.internal_interface());
        let profiles = CoreProfiles::new(
            config.clone(),
            global.clone(),
            store,
            Arc::new(AtomicU32::new(0)),
            Arc::new(RwLock::new(std::collections::HashSet::new())),
        )
        .unwrap();

        let dummy_profile = Arc::new(Profile::new(Profile {
            source: pm_profile::SOURCE_LOCAL.to_string(),
            name: "test".to_string(),
            ..Profile::default()
        }));
        let lp = Arc::new(LayeredProfile::new(dummy_profile, &config, &global));
        for idx in 0..(MAX_LAYERED_CACHE + 250) {
            profiles.insert_layered_cached(format!("proc-{idx}"), Arc::clone(&lp));
        }
        assert!(profiles.layered.read().unwrap().len() <= MAX_LAYERED_CACHE);
    }

    #[test]
    fn windows_svchost_and_winstore_tag_profiles() {
        let mut dns_proc = Process::empty("dns-1");
        dns_proc.pid = 4242;
        dns_proc.path = r"C:\Windows\System32\svchost.exe".to_string();
        dns_proc.tags.push(pm_process::Tag {
            key: "svchost".to_string(),
            value: "dnscache".to_string(),
        });
        assert_eq!(
            special_profile_id_for(&dns_proc),
            Some(SYSTEM_RESOLVER_PROFILE_ID)
        );

        let mut bits_proc = Process::empty("bits-1");
        bits_proc.pid = 4243;
        bits_proc.path = r"C:\Windows\System32\svchost.exe".to_string();
        bits_proc.tags.push(pm_process::Tag {
            key: "svchost".to_string(),
            value: "BITS".to_string(),
        });
        let bits_profile = tag_profile_for(&bits_proc).expect("svchost tag profile");
        assert_eq!(bits_profile.name, "BITS");
        assert_eq!(bits_profile.fingerprints.len(), 1);
        assert_eq!(bits_profile.fingerprints[0].key, "svchost");
        assert_eq!(bits_profile.fingerprints[0].value, "BITS");

        let mut uwp_proc = Process::empty("uwp-1");
        uwp_proc.pid = 4244;
        uwp_proc.path = r"C:\Program Files\WindowsApps\App_1.0\app.exe".to_string();
        uwp_proc.tags.push(pm_process::Tag {
            key: "winstore-app-name".to_string(),
            value: "Microsoft.WindowsStore".to_string(),
        });
        uwp_proc.tags.push(pm_process::Tag {
            key: "winstore-publisher-id".to_string(),
            value: "8wekyb3d8bbwe".to_string(),
        });
        let uwp_profile = tag_profile_for(&uwp_proc).expect("winstore tag profile");
        assert_eq!(uwp_profile.name, "Microsoft.WindowsStore");
        assert_eq!(uwp_profile.fingerprints.len(), 2);
        assert_eq!(uwp_profile.fingerprints[0].key, "winstore-app-name");
        assert_eq!(uwp_profile.fingerprints[1].key, "winstore-publisher-id");
        assert_eq!(uwp_profile.fingerprints[1].value, "8wekyb3d8bbwe");
    }

    #[test]
    fn concurrent_layered_for_same_process_creates_single_profile() {
        let config = Config::new();
        pm_profile::options::register_options(&config).unwrap();
        let global = Arc::new(GlobalProfileConfig::new(&config));
        let databases = Arc::new(pm_database::Databases::without_disk());
        databases.register_injected("core", "core").unwrap();
        databases
            .inject("core", Box::new(pm_database::MemoryStorage::new()))
            .unwrap();
        let store = ProfileStore::new(databases.internal_interface());
        let profiles = Arc::new(
            CoreProfiles::new(
                config,
                global,
                store,
                Arc::new(AtomicU32::new(0)),
                Arc::new(RwLock::new(std::collections::HashSet::new())),
            )
            .unwrap(),
        );

        let barrier = Arc::new(std::sync::Barrier::new(8));
        let handles: Vec<_> = (0..8)
            .map(|idx| {
                let profiles = Arc::clone(&profiles);
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    let mut proc = Process::empty(&format!("proc-key-{idx}"));
                    proc.pid = 5000 + idx;
                    proc.path = "/usr/bin/vesktop".to_string();
                    barrier.wait();
                    profiles
                        .layered_for(&proc)
                        .expect("profile created")
                        .local_profile()
                        .id
                        .clone()
                })
            })
            .collect();

        let ids: Vec<String> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        for id in &ids {
            assert_eq!(id, &ids[0]);
        }
        assert_eq!(profiles.store().all(SOURCE_LOCAL).unwrap().len(), 1);
    }

    #[test]
    fn windows_packet_payload_layout_handles_layer3_and_layer4() {
        // Layer 4 UDP: 8-byte header + 4-byte payload
        let udp_l4 = [0x13, 0x88, 0x00, 0x35, 0x00, 0x0c, 0x00, 0x00, 1, 2, 3, 4];
        let (off, icmp) = win_packet_payload_layout(pm_interception::packet::PROTO_UDP, 4, &udp_l4);
        assert_eq!(off, Some(8));
        assert_eq!(icmp, pm_firewall::packet::IcmpType::NoLayer);
        assert_eq!(&udp_l4[off.unwrap()..], &[1, 2, 3, 4]);

        // Layer 4 ICMP: type 8
        let icmp_l4 = [8, 0, 0, 0];
        let (off, icmp) = win_packet_payload_layout(pm_interception::packet::PROTO_ICMP, 4, &icmp_l4);
        assert_eq!(off, None);
        assert_eq!(icmp, pm_firewall::packet::IcmpType::Type(8));

        // Layer 3 IPv4 UDP: 20-byte IP + 8-byte UDP + 4-byte payload
        let mut ip_l3 = vec![
            0x45, 0, 0, 32, 0, 0, 0, 0, 64, 17, 0, 0, 10, 0, 0, 1, 1, 1, 1, 1,
        ];
        ip_l3.extend_from_slice(&udp_l4);
        let (off, icmp) = win_packet_payload_layout(pm_interception::packet::PROTO_UDP, 3, &ip_l3);
        assert_eq!(off, Some(28));
        assert_eq!(icmp, pm_firewall::packet::IcmpType::NoLayer);
        assert_eq!(&ip_l3[off.unwrap()..], &[1, 2, 3, 4]);

        // Empty payload
        let (off, icmp) = win_packet_payload_layout(pm_interception::packet::PROTO_TCP, 4, &[]);
        assert_eq!(off, None);
        assert_eq!(icmp, pm_firewall::packet::IcmpType::NoLayer);
    }

    #[test]
    fn extracts_windows_process_names_from_profile_paths_and_globs() {
        let mut prof = pm_profile::Profile {
            id: "local/discord".into(),
            source: SOURCE_LOCAL.into(),
            ..Default::default()
        };
        prof.presentation_path = r"C:\Users\alice\AppData\Local\Discord\app-1.0.9165\Discord.exe".into();
        prof.linked_path = r"C:/Program Files/Mozilla Firefox/firefox.exe".into();
        prof.fingerprints = vec![
            Fingerprint::new(
                FINGERPRINT_TYPE_PATH,
                "",
                FINGERPRINT_OPERATION_GLOB,
                r"C:\Users\*\AppData\Local\Discord\app-*\Discord.exe",
            ),
            Fingerprint::new(
                FINGERPRINT_TYPE_PATH,
                "",
                FINGERPRINT_OPERATION_GLOB,
                r"C:\Temp\*.exe",
            ),
            Fingerprint::new(
                FINGERPRINT_TYPE_PATH,
                "",
                pm_profile::FINGERPRINT_OPERATION_REGEX,
                r"^C:\\Other\\regex\.exe$",
            ),
        ];

        assert_eq!(
            extract_profile_process_names(&prof),
            vec!["discord.exe".to_string(), "firefox.exe".to_string()]
        );
    }

    #[test]
    fn notifies_when_new_app_profile_is_created() {
        let config = Config::new();
        pm_profile::options::register_options(&config).unwrap();
        pm_firewall::register_options(&config).unwrap();
        let global = Arc::new(GlobalProfileConfig::new(&config));
        let databases = Arc::new(pm_database::Databases::without_disk());
        databases.register_injected("core", "core").unwrap();
        databases
            .inject("core", Box::new(pm_database::MemoryStorage::new()))
            .unwrap();
        let store = ProfileStore::new(databases.internal_interface());
        let profiles = CoreProfiles::new(
            config.clone(),
            global,
            store,
            Arc::new(AtomicU32::new(0)),
            Arc::new(RwLock::new(std::collections::HashSet::new())),
        )
        .unwrap();
        let notifications = Arc::new(pm_notifications::Notifications::new());
        profiles.set_notifications(Arc::clone(&notifications));

        let mut proc1 = Process::empty("app-1");
        proc1.pid = 7001;
        proc1.path = "/usr/bin/my-new-app".to_string();
        let lp = profiles.layered_for(&proc1).expect("profile created");
        let event_id = format!("filter:new-app-{}", lp.local_profile().id);
        let n = notifications
            .get(&event_id)
            .expect("new app notification")
            .snapshot();
        assert_eq!(n.title, "New App Detected");
        assert!(n.show_on_system);
        assert!(n.message.contains("/usr/bin/my-new-app"));

        config
            .set_config_option(
                pm_firewall::CFG_OPTION_NOTIFY_NEW_APPS_KEY,
                serde_json::Value::Bool(false),
            )
            .unwrap();
        let mut proc2 = Process::empty("app-2");
        proc2.pid = 7002;
        proc2.path = "/usr/bin/silent-app".to_string();
        let lp2 = profiles.layered_for(&proc2).expect("second profile created");
        let event_id2 = format!("filter:new-app-{}", lp2.local_profile().id);
        assert!(notifications.get(&event_id2).is_none());
    }
}
